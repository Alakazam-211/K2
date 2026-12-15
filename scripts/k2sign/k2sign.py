"""k2sign: the release signer that runs as the `_k2sign` macOS user.

prd-signing-user-v1 (rev 2) §4, slices S1 + S2. Installed by
scripts/k2sign/install.sh as /usr/local/libexec/k2sign/k2sign.py (root:wheel
0644) and run ONLY through the root-owned wrappers next to it:

  sudo -n -u _k2sign /usr/local/libexec/k2sign/k2sign <verb> ...   (z3thon, no password)
  sudo /usr/local/libexec/k2sign/k2sign-admin <verb> ...            (root, admin password)

The wrappers start this file with a fixed environment (env -i, fixed PATH and
HOME, umask 077) and the Command Line Tools python3 with -I (not Xcode's:
/Applications is admin-writable). This file runs only
root-owned binaries by absolute path: the pinned minisign next to it,
/usr/bin/openssl (LibreSSL), nothing from /opt/homebrew (owned by z3thon).

Signer verbs (the whole surface; anything else exits 2):
  preflight <version>
  challenge <version> <base-commit> <asset>... [--windows] [--reapprove | --replace]   -> challenge JSON
              (--replace: a new base or asset list for a version whose earlier approval
               signed nothing; still one Touch ID, the old session is kept aside)
  challenge ... --format sa1            -> the signed-approval payload (K2-SIGNED-APPROVAL-1,
              prd-signed-approvals-v1) for the enrolled approver keys that meet `require`
  approve <nonce> [--record]            (on stdin: K2 Release Approve's DER signature, or with
                                         --record a signed-approval record)              -> session id
  sign <u1|u2> <asset> <version> raw|b64   (file bytes on stdin)           -> signature
              (asset web-bundle-manifest-<brand>.json: the relays' web-client manifest,
               u2 only, its content checked and its serial above the brand's last)
  ac <role> <version> [<name>]             (file bytes on stdin)           -> the file, Authenticode-signed
  ac-selfcheck                             a token and one test signature of a fixed stub
  status <version>                                                         -> JSON
  compute-evidence <version>   (L1+V1 signed receipts + commit object on stdin, S3b)
  compute-pins                 (the pinned controller and compute nodes)    -> JSON
  compute-rehearse             (a shadow run's bundle on stdin: every S3b check but the
                                tag, against the real pins; read-only)       -> JSON
  image-challenge              (a pool guest image's unsigned manifest on stdin) -> the
                                signed-approval payload, kind k2.pool-image (the owner's card)
  sign-image <nonce>           (that card's signed-approval record on stdin) -> the signed
                                manifest.json (P-256 image key; policy image_signing = on)
Admin verbs (root):
  set-approver <pem>    repin    approve <version> <base> <asset>... [--windows] [--reapprove]
  generate-u2           import u1 <key file> [--password-stdin]
  pin-compute-controller <fp> <key>    pin-compute-node <name> <pem> <fp>    unpin-compute-node <name>
  clear-compute-evidence <version>
  cancel-session <version> [--restore-last-version <x.y.z>]   (only a session that signed nothing)
  reset-unpublished <version> --not-published   (a version signed under but never published:
              its session, asset registry and compute evidence set aside, the fix audited;
              through scripts/k2sign/reset-unpublished.sh, which checks it was never published)
  open-line <major.minor> --from-tag v<x.y.z> [--commit <sha>]   (an older release line opened as a
              maintenance line: a version on it must be above the line's last version, and its base
              on GitHub's release/<major.minor>, descended from the tag; audited
              RELEASE-LINE-OPENED-BY-ADMIN. The newest line, state/last_version's, needs no opening)
  close-line <major.minor>   (no new approval on that maintenance line; audited)
  add-approver <name> <pem> --person P --check C --view V [--words "..."]
  add-approver <name> --attest <phone enrolment bundle> --person P [--words "..."]   enrol-challenge
  remove-approver <name>    list-approvers
  azure-keygen          azure-secret [--stdin]
  generate-image-key <kid>    remove-image-key <kid>   (pool image keys, at most 2)

Exit codes: 0 ok; 2 usage; 3 refused (one red line saying why); 4 internal.

Fail closed: every check that can't run is a refusal. Files come in on
stdin and are written to the signer's own tmp, so what is checked is what
is signed. No path from the caller is ever opened by the signer verbs.

Test mode: K2SIGN_TEST_ROOT=<dir> moves /usr/local/libexec/k2sign,
/usr/local/etc/k2sign and /var/k2sign under <dir>. It is REFUSED when the
process runs as root or as the signing user, so it can't open a hole even
if sudo's env_reset were ever loosened. Only in test mode are these read:
K2SIGN_TEST_NOW (epoch seconds), K2SIGN_TEST_SIGNER_USER (a user name that
counts as the signing user: it can only add refusals) and
K2SIGN_TEST_EVIDENCE=accept (stands in for the S3 per-file checks; the
compute-evidence verb never takes it).
One variable is read outside test mode: K2SIGN_SUDO_USER, which the admin
wrapper sets from sudo's SUDO_USER, names who ran open-line or close-line
in the audit log. It decides nothing.

Release lines (major.minor): see "release lines" below. The newest line
(state/last_version's) works as it always did; an older line is signed only
after an admin's open-line, with its own last version and its own branch.
"""

import base64
import calendar
import errno
import fcntl
import grp
import hashlib
import json
import os
import pwd
import re
import secrets
import shutil
import signal
import stat
import struct
import subprocess
import sys
import tempfile
import time

SIGNER_USER = "_k2sign"
EXIT_OK, EXIT_USAGE, EXIT_REFUSED, EXIT_INTERNAL = 0, 2, 3, 4
SYS_PATH = "/usr/bin:/bin:/usr/sbin:/sbin"
OPENSSL = "/usr/bin/openssl"
SELF_TEST_ASSET = "k2-preflight-self-test"
# A release is x.y.z or a release candidate x.y.z-rc.N (N from 1; 0.47.5): an
# rc rehearses a full signed release before x.y.z is spent. Order is SemVer's
# (vtuple): 0.47.4 < 0.47.5-rc.1 < 0.47.5-rc.2 < 0.47.5, so "strictly above the
# last approved version" keeps its meaning: after 0.47.5-rc.1 the signer takes
# rc.2 or 0.47.5, after 0.47.5 never a 0.47.5-rc.N. FINAL_VERSION_RE is x.y.z
# alone: what a tag a line is opened from, or a successor note, must name.
VERSION_RE = re.compile(r"^(0|[1-9][0-9]{0,5})\.(0|[1-9][0-9]{0,5})\.(0|[1-9][0-9]{0,5})(?:-rc\.([1-9][0-9]{0,5}))?$")
FINAL_VERSION_RE = re.compile(r"^(0|[1-9][0-9]{0,5})\.(0|[1-9][0-9]{0,5})\.(0|[1-9][0-9]{0,5})$")
# What an approval says a release candidate is, on every screen that shows it.
RC_LABEL = "test release (release candidate): held, never Latest, never on the stable update feed"
ASSET_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$")
BASE_RE = re.compile(r"^[0-9a-f]{40}$")
NONCE_RE = re.compile(r"^[0-9a-f]{32}$")
# The files whose hashes pins.sha256 must hold (approver.pem once enrolled).
PINNED_LIBEXEC = ("k2sign", "k2sign-admin", "k2sign.py", "minisign", "gh", "gh-release.zip", "check-daemon-asset.py",
                  "authenticode.py")
PINNED_ETC = ("policy", "pubkeys", "ac-roots.pem")
# Installed only when Authenticode is set up; pinned whenever they exist.
PINNED_AC_TOOLS = ("jsign.jar", "jre.manifest")
POLICY_KEYS = {
    "approval", "session_hours", "challenge_minutes", "max_stdin_mb",
    "assets.u1", "assets.u2", "windows_assets", "repo", "repo_names",
    "github_api", "daemon_workflow", "release_commit_files", "apple_team",
    "compute_assets", "compute_argv", "compute_needs", "compute_artifacts", "compute_secret_env",
    "compute_secret_env_optional", "compute_dual_names", "compute_receipt_max_hours",
    "compute_argv_aarch64", "compute_needs_aarch64", "compute_dual_names_aarch64",
    "compute_aarch64_zig_sha256", "compute_aarch64_zigbuild_sha256", "require", "require_attest",
    "mac_apps", "k5_assets.u1", "k5_assets.u2", "k5_windows_assets", "mac_apps_x64", "mac_apps_handover",
    "successor_app", "compute_brand_dirs",
    "ac.enabled", "ac.subject_o", "ac.issuer_prefix", "ac.endpoint", "ac.account", "ac.profile", "ac.tenant",
    "ac.client", "ac.tsa", "ac.max_per_role", "ac.pinned.frpc", "ac.pinned.nsis_plugins",
    "image_signing",
}
# Policy keys a policy file older than them may leave out: the strictest value.
# require: the check and view a release approval needs (prd-signed-approvals-v1
# Question 1: the face or fingerprint, on the phone).
# image_signing: the sign-image mode (pool images), off unless the policy says on.
# mac_apps and the k5_ names: a policy from before them
# knows K2's app only, and signs no K5 name.
# mac_apps_x64 (0.47.0): the Mac apps that also ship an Intel (x86_64) build;
# a policy from before it signs no Intel file.
# mac_apps_handover (0.47.0): the Mac apps that carry the handover's
# receiver, <name> Handover.app; a policy from before it lets no app carry one.
# compute_brand_dirs (0.47.3): the brand folders a compute build's plan may
# name (BUILD_BRAND_DIR); a policy from before it takes only plans without a
# brand, which build brand k2 (and a K5 release refuses those).
POLICY_DEFAULTS = {"require": "biometric device", "require_attest": "production",
                   "mac_apps": "K2:dev.k2.app", "k5_assets.u1": "", "k5_assets.u2": "", "k5_windows_assets": "",
                   "mac_apps_x64": "", "mac_apps_handover": "", "successor_app": "", "compute_brand_dirs": "",
                   "image_signing": "off"}
LINUX_DAEMONS = {"k2-daemon-linux-x86_64": "x86_64", "k2-daemon-linux-aarch64": "aarch64"}
# The k5 command's program (crates/k5-cli), installed beside the Linux daemon
# in /usr/bin by install-daemon.sh as root: signed with the same U2 key, from
# the same builds, on the same evidence as the daemon (K2's ruling). U1 never
# signs it: no install older than 0.46.6 fetches it.
LINUX_K5 = {"k5-cli-linux-x86_64": "x86_64", "k5-cli-linux-aarch64": "aarch64"}
# Every Linux file the signer signs from a release build, and its arch.
LINUX_BUILT = dict(LINUX_DAEMONS, **LINUX_K5)
K5_MARK_RE = re.compile(rb"K5_CLI_VERSION=([0-9A-Za-z.+-]+)\x00")
ELF_MACHINES = {"x86_64": 62, "aarch64": 183}
# The standalone macOS daemons and their arch (0.47.0 adds the Intel Mac's;
# Rosson 12-03: a separate x86_64 build, never universal).
MAC_DAEMONS = {"k2-daemon-macos-aarch64": "aarch64", "k2-daemon-macos-x86_64": "x86_64"}
MAC_DAEMON = "k2-daemon-macos-aarch64"
MAC_DAEMON_X64 = "k2-daemon-macos-x86_64"
# K2 Screen.app, the remote desktop helper (prd-remote-desktop-tab-v1 D3):
# the one K2 process that holds Screen Recording and Accessibility. Its
# bundle's name and id come from the app (mac_apps); its program is k2-deskd.
SCREEN_EXE = "k2-deskd"
# <name> Handover.app (0.47.0, the K2 -> K5 handover's receiver, K5 only):
# Contents/Helpers/<name> Handover.app running k5-handover, its bundle id
# and signing identifier <id>.handover. K2 0.46.20 serves the handover only
# to it, and checks what this checks: our team, the hardened runtime with
# the hard and kill flags (and library validation), no entitlements at all,
# a signed version (here: this release's). An app policy mac_apps_handover
# doesn't name must carry none.
HANDOVER_EXE = "k5-handover"
HANDOVER_FLAGS = ("runtime", "kill", "hard", "library-validation")
# Only K5's app carries it (policy mac_apps_handover may name no other id),
# and its program carries K5's brand mark: K2 0.46.20 refuses a helper
# whose mark isn't "k5" (k5_bridge/peer.rs, peer-check:brand).
K5_APP_ID = "dev.k5.app"
HANDOVER_MARK = "k5"
# The brand mark (crates/k2-brand/src/mark.rs): a 32-byte block,
# BRAND_MARK_PREFIX, an id of [a-z0-9-], then only NULs. find_mark_in below
# is that file's find_mark_in, line for line (K2 reads it so).
BRAND_MARK_PREFIX = b"K5_BRAND_MARK="
BRAND_MARK_LEN = 32
# Entitlements it must never carry: anything that lets another process
# attach to it or load code into it would hand out both grants.
SCREEN_FORBIDDEN = (
    "com.apple.security.get-task-allow",
    "com.apple.security.cs.allow-dyld-environment-variables",
    "com.apple.security.cs.disable-library-validation",
    "com.apple.security.cs.allow-jit",
    "com.apple.security.cs.allow-unsigned-executable-memory",
)
# The successor block (crates/k2-release-keys/src/successor.rs): K5 ships as
# a new app; a release may carry a signed block saying so. U2 only (old
# installs don't read it). successor_evidence checks it before signing.
SUCCESSOR_ASSET = "k2-successor.json"
# Keep equal to SUCCESSOR_URL_ALLOW in crates/k2-release-keys (a test reads
# both): exact hosts, or host/path-prefix.
SUCCESSOR_URL_ALLOW = ("github.com/Alakazam-211/", "k2.dev", "k5.dev")
# minReceiver (the lowest K5 handover helper a K2 serves): SemVer 2.0, as
# scripts/successor-block.py and crates/k2-release-keys read it.
SUCCESSOR_SEMVER_RE = re.compile(
    r"^(?:0|[1-9][0-9]{0,8})\.(?:0|[1-9][0-9]{0,8})\.(?:0|[1-9][0-9]{0,8})"
    r"(?:-(?:0|[1-9][0-9]{0,8}|[0-9]*[A-Za-z-][0-9A-Za-z-]*)(?:\.(?:0|[1-9][0-9]{0,8}|[0-9]*[A-Za-z-][0-9A-Za-z-]*))*)?"
    r"(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$"
)
# The Mac apps the signer knows (policy mac_apps): each is
# <name>.app in <name>.app.tar.gz, bundle id <id>, with <name> Daemon.app
# (<id>.daemon) holding k2-ptyd (<id>.ptyd) and <name> Screen.app
# (<id>.screen); the program names stay K2's (brand [machine]). A third
# field names Contents/MacOS/k5-cli's identifier, checked when given.
MAC_APP_NAME_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,31}$")
BUNDLE_ID_RE = re.compile(r"^[a-z][a-z0-9-]*(\.[a-z0-9][a-z0-9-]*)+$")
K5_CLI_EXE = "k5-cli"
MARKER_RE = re.compile(rb"K2_DAEMON_BUILD v=([0-9.]{1,32}(?:-rc\.[0-9]{1,6})?) os=([a-z]{1,16}) arch=([a-z0-9_]{1,16});")
# No tool may hold the signer's one lock forever: every other signature, in a live
# release, waits behind it.
TOOL_TIMEOUT = 600
TOKEN_RE = re.compile(r"^(github_pat_[A-Za-z0-9_]{20,255}|gh[pousr]_[A-Za-z0-9]{20,255})$")
# owner/name, as GitHub API paths and attestation identities carry it.
REPO_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9-]{0,38}/[A-Za-z0-9._-]{1,100}$")


class Refused(Exception):
    pass


class Usage(Exception):
    pass


# ── where things are ───────────────────────────────────────────────────────

class Ctx:
    def __init__(self, admin):
        self.admin = admin
        self.test_root = os.environ.get("K2SIGN_TEST_ROOT", "")
        self.test = bool(self.test_root)
        self.euid = os.geteuid()
        try:
            self.signer = pwd.getpwnam(SIGNER_USER)
        except KeyError:
            self.signer = None
        self._check_identity()
        r = self.test_root
        self.libexec = r + "/usr/local/libexec/k2sign"
        self.etc = r + "/usr/local/etc/k2sign"
        self.var = r + "/var/k2sign"
        self.minisign = self.libexec + "/minisign"
        self.keys = self.var + "/keys"
        self.state = self.var + "/state"
        self.audit_dir = self.var + "/audit"
        self.tmp = self.var + "/tmp"

    def _check_identity(self):
        if self.test:
            if not os.path.isabs(self.test_root) or not os.path.isdir(self.test_root):
                raise Refused("K2SIGN_TEST_ROOT must be an existing absolute directory")
            refused_uids = {0}
            if self.signer is not None:
                refused_uids.add(self.signer.pw_uid)
            extra = os.environ.get("K2SIGN_TEST_SIGNER_USER", "")
            if extra:
                try:
                    refused_uids.add(pwd.getpwnam(extra).pw_uid)
                except KeyError:
                    raise Refused("K2SIGN_TEST_SIGNER_USER names no user: %s" % extra)
            if self.euid in refused_uids:
                raise Refused("test mode (K2SIGN_TEST_ROOT) is refused as %s: the signing user and root never take test overrides"
                              % pwd.getpwuid(self.euid).pw_name)
            return
        if self.admin:
            if self.euid != 0:
                raise Refused("k2sign-admin runs only as root (sudo /usr/local/libexec/k2sign/k2sign-admin ...)")
            if self.signer is None:
                raise Refused("there is no %s user (run scripts/k2sign/install.sh first)" % SIGNER_USER)
        else:
            if self.signer is None or self.euid != self.signer.pw_uid:
                raise Refused("k2sign runs only as %s (sudo -n -u %s /usr/local/libexec/k2sign/k2sign ...)"
                              % (SIGNER_USER, SIGNER_USER))

    def now(self):
        if self.test and os.environ.get("K2SIGN_TEST_NOW"):
            return int(os.environ["K2SIGN_TEST_NOW"])
        return int(time.time())

    def test_evidence_accept(self):
        return self.test and os.environ.get("K2SIGN_TEST_EVIDENCE") == "accept"

    def github_api(self, pol):
        """Production: the policy's https API. Test mode may point at a local fake."""
        api = pol["github_api"]
        if self.test and os.environ.get("K2SIGN_TEST_GITHUB_API"):
            api = os.environ["K2SIGN_TEST_GITHUB_API"]
            if not re.match(r"^http://127\.0\.0\.1:[0-9]{2,5}$", api):
                raise Refused("K2SIGN_TEST_GITHUB_API must be http://127.0.0.1:<port>")
        elif not api.startswith("https://"):
            raise Refused("policy: github_api must be https")
        return api.rstrip("/")

    def anchor(self, pol):
        """The code-signing anchor every Mac file must meet: Apple-issued
        Developer ID for our team. Test mode may swap it (ad hoc fixtures)."""
        if self.test and os.environ.get("K2SIGN_TEST_ANCHOR"):
            return os.environ["K2SIGN_TEST_ANCHOR"]
        team = pol["apple_team"]
        if not re.match(r"^[A-Z0-9]{10}$", team):
            raise Refused("policy: apple_team must be a 10-character team id")
        return ('anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists '
                'and certificate leaf[field.1.2.840.113635.100.6.1.13] exists '
                'and certificate leaf[subject.OU] = "%s"' % team)

    def test_notarized(self):
        return self.test and os.environ.get("K2SIGN_TEST_NOTARIZED") == "1"

    def ac_token_url(self, pol):
        """Production: Entra's token endpoint. Test mode may point at a local fake."""
        if self.test and os.environ.get("K2SIGN_TEST_AC_TOKEN_URL"):
            url = os.environ["K2SIGN_TEST_AC_TOKEN_URL"]
            if not re.match(r"^http://127\.0\.0\.1:[0-9]{2,5}/", url):
                raise Refused("K2SIGN_TEST_AC_TOKEN_URL must be http://127.0.0.1:<port>/...")
            return url
        return "https://login.microsoftonline.com/%s/oauth2/v2.0/token" % pol["ac.tenant"]

    def ac_test_store(self):
        """Test mode: a PKCS12 file stands in for Azure's signing service."""
        return os.environ.get("K2SIGN_TEST_AC_STORE", "") if self.test else ""

    def ac_test_tsa(self):
        """Test mode: a local timestamp server, or `none` for no timestamp."""
        return os.environ.get("K2SIGN_TEST_AC_TSA", "") if self.test else ""

    def own(self, path):
        """Admin writes under /var/k2sign belong to the signing user. Never
        through a symlink (k2-signer review N1): lchown, not chown."""
        if self.admin and not self.test:
            os.chown(path, self.signer.pw_uid, self.signer.pw_gid, follow_symlinks=False)

    def fown(self, fd):
        """The same, on an open file descriptor (fchown)."""
        if self.admin and not self.test:
            os.fchown(fd, self.signer.pw_uid, self.signer.pw_gid)


# ── small helpers ──────────────────────────────────────────────────────────

def say(msg):
    sys.stderr.write("k2sign: %s\n" % msg)


def iso(epoch):
    return time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(epoch))


def hhmm(epoch):
    return time.strftime("%Y-%m-%d %H:%M UTC", time.gmtime(epoch))


def sha256_file(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def vtuple(v):
    """The SemVer order of x.y.z and x.y.z-rc.N (VERSION_RE): a release
    candidate sorts below its release, rc.N by N. Anything else raises."""
    m = VERSION_RE.match(v or "")
    if not m:
        raise Refused("not a version: %r" % v)
    x, y, z, rc = m.groups()
    return (int(x), int(y), int(z)) + ((0, int(rc)) if rc is not None else (1, 0))


def is_rc(v):
    """x.y.z-rc.N (a release candidate: a test release, always held)."""
    m = VERSION_RE.match(v or "")
    return bool(m) and m.group(4) is not None


def version_label(v):
    """The version as an approval shows it: an rc says it is a test release."""
    return "%s (%s)" % (v, RC_LABEL) if is_rc(v) else v


def check_version(v):
    if not VERSION_RE.match(v or ""):
        raise Usage("bad version %r (x.y.z, or a release candidate x.y.z-rc.N)" % v)
    return v


def check_asset_name(a):
    if not ASSET_RE.match(a or ""):
        raise Usage("bad asset name %r" % a)
    return a


# ── files under /var/k2sign: never through a symlink (k2-signer review N1) ─
#
# /var/k2sign belongs to the signing user, so anything below it may be a
# symlink that user planted. When root works there (k2sign-admin), a path
# that followed it could write or chown a root file. So every folder below
# /var/k2sign is opened component by component with O_NOFOLLOW, files are
# opened relative to that descriptor with O_NOFOLLOW | O_NOCTTY, and mode
# and owner are set on the open descriptor.

DIR_FLAGS = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | getattr(os, "O_CLOEXEC", 0)
FILE_FLAGS = os.O_NOFOLLOW | os.O_NOCTTY | getattr(os, "O_CLOEXEC", 0)


def var_split(ctx, path):
    """(folder below /var/k2sign, name) of a path under it, else None."""
    var = getattr(ctx, "var", None)  # (tests pass a bare stand-in for Ctx)
    if not var or not path.startswith(var + "/"):
        return None
    folder, _, name = path[len(var) + 1:].rpartition("/")
    return folder, name


def var_dirfd(ctx, rel, create=True):
    """A descriptor of /var/k2sign/<rel>, a real folder at every step; missing
    folders are made 0700 and given to the signing user. None when one is
    missing and not create."""
    try:
        fd = os.open(ctx.var, DIR_FLAGS)
    except OSError as e:
        raise Refused("%s: %s (it must be a real folder)" % (ctx.var, e.strerror))
    at = ctx.var
    for part in [x for x in rel.split("/") if x]:
        if part in (".", ".."):
            os.close(fd)
            raise Refused("%s: not a plain path below %s" % (rel, ctx.var))
        at = at + "/" + part
        try:
            nfd = os.open(part, DIR_FLAGS, dir_fd=fd)
        except FileNotFoundError:
            if not create:
                os.close(fd)
                return None
            try:
                os.mkdir(part, 0o700, dir_fd=fd)
            except FileExistsError:
                pass
            try:
                nfd = os.open(part, DIR_FLAGS, dir_fd=fd)
            except OSError as e:
                os.close(fd)
                raise Refused("%s: %s (a symlink or not a folder: refused)" % (at, e.strerror))
            os.fchmod(nfd, 0o700)
            ctx.fown(nfd)
        except OSError as e:
            os.close(fd)
            raise Refused("%s: %s (a symlink or not a folder: refused)" % (at, e.strerror))
        os.close(fd)
        fd = nfd
    return fd


def check_opened(ctx, fd, path):
    """A file opened under /var/k2sign is a plain file with one link and, in
    production, the signing user's (a hard link to a root file is refused)."""
    st = os.fstat(fd)
    if not stat.S_ISREG(st.st_mode) or st.st_nlink != 1:
        raise Refused("%s: not a plain, single-link file: refused" % path)
    if not ctx.test and ctx.signer is not None and st.st_uid != ctx.signer.pw_uid and st.st_size > 0:
        raise Refused("%s: not the signing user's file: refused" % path)
    return st


def write_file(ctx, path, data, mode=0o600):
    data = data if isinstance(data, bytes) else data.encode()
    sp = var_split(ctx, path)
    if sp is None:
        tmp = "%s.tmp-%s" % (path, secrets.token_hex(4))
        fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_EXCL | FILE_FLAGS, mode)
        try:
            with os.fdopen(fd, "wb") as f:
                f.write(data)
                f.flush()
                os.fsync(f.fileno())
                os.fchmod(f.fileno(), mode)
            os.rename(tmp, path)
        except BaseException:
            try:
                os.unlink(tmp)
            except OSError:
                pass
            raise
        return
    folder, name = sp
    dfd = var_dirfd(ctx, folder)
    tmp = "%s.tmp-%s" % (name, secrets.token_hex(4))
    try:
        fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_EXCL | FILE_FLAGS, mode, dir_fd=dfd)
        try:
            with os.fdopen(fd, "wb") as f:
                f.write(data)
                f.flush()
                os.fsync(f.fileno())
                os.fchmod(f.fileno(), mode)
                ctx.fown(f.fileno())
            # renameat replaces a symlink at name, never its target.
            os.rename(tmp, name, src_dir_fd=dfd, dst_dir_fd=dfd)
        except BaseException:
            try:
                os.unlink(tmp, dir_fd=dfd)
            except OSError:
                pass
            raise
    finally:
        os.close(dfd)


def append_text(ctx, path, text, header=None):
    """Append to a file (registries, audit), writing header first when the
    file is new; never through a symlink or a hard link."""
    sp = var_split(ctx, path)
    if sp is None:
        raise Refused("internal: append outside %s: %s" % (ctx.var, path))
    folder, name = sp
    dfd = var_dirfd(ctx, folder)
    try:
        try:
            fd = os.open(name, os.O_WRONLY | os.O_CREAT | os.O_APPEND | FILE_FLAGS, 0o600, dir_fd=dfd)
        except OSError as e:
            raise Refused("%s: %s (a symlink is refused)" % (path, e.strerror))
    finally:
        os.close(dfd)
    try:
        st = check_opened(ctx, fd, path)
        ctx.fown(fd)
        out = (header + "\n" if header and st.st_size == 0 else "") + text
        os.write(fd, out.encode())
        os.fsync(fd)
    finally:
        os.close(fd)


def unlink_var(ctx, path):
    """Remove a file under /var/k2sign (unlinkat: a symlink, never its target)."""
    folder, name = var_split(ctx, path)
    dfd = var_dirfd(ctx, folder, create=False)
    if dfd is None:
        return
    try:
        os.unlink(name, dir_fd=dfd)
    except FileNotFoundError:
        pass
    finally:
        os.close(dfd)


def mkdirs(ctx, path, mode=0o700):
    sp = var_split(ctx, path + "/x")
    if sp is not None:
        os.close(var_dirfd(ctx, sp[0]))
        return
    if os.path.islink(path):
        raise Refused("%s is a symlink: refused" % path)
    if not os.path.isdir(path):
        os.makedirs(path, mode)
        os.chmod(path, mode)


def mode_of(path):
    return stat.S_IMODE(os.lstat(path).st_mode)


def run(argv, stdin=None, input_bytes=None, timeout=TOOL_TIMEOUT):
    """Run a root-owned tool by absolute path in a fixed environment."""
    if not os.path.isabs(argv[0]):
        raise Refused("internal: refusing to run a tool by a relative name: %s" % argv[0])
    try:
        p = subprocess.run(argv, stdin=stdin, input=input_bytes, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                           env={"PATH": SYS_PATH, "LANG": "C"}, cwd="/", timeout=timeout)
    except subprocess.TimeoutExpired:
        raise Refused("%s took longer than %d s" % (os.path.basename(argv[0]), timeout))
    return p.returncode, p.stdout, p.stderr


# ── pins, policy, public keys ──────────────────────────────────────────────

def check_root_owned(ctx, path):
    """Production: a file the signer trusts is root-owned and writable by root only."""
    if ctx.test:
        return
    st = os.lstat(path)
    if stat.S_ISLNK(st.st_mode):
        raise Refused("%s is a symlink" % path)
    if st.st_uid != 0 or (st.st_mode & 0o022):
        raise Refused("%s must be owned by root and writable only by root" % path)


def pinned_files(ctx):
    files = [("libexec/" + n, os.path.join(ctx.libexec, n)) for n in PINNED_LIBEXEC]
    files += [("etc/" + n, os.path.join(ctx.etc, n)) for n in PINNED_ETC]
    for n in ("approver.pem", COMPUTE_PINS, IMAGE_KEYS):
        p = os.path.join(ctx.etc, n)
        if os.path.exists(p):
            files.append(("etc/" + n, p))
    # Signed-approval keys (k2sign-admin add-approver): every file in the folder.
    ad = os.path.join(ctx.etc, APPROVERS)
    if os.path.isdir(ad):
        for n in sorted(os.listdir(ad)):
            files.append(("etc/%s/%s" % (APPROVERS, n), os.path.join(ad, n)))
    approver = os.path.join(ctx.etc, "approver.pem")
    if os.path.exists(approver):
        files.append(("etc/approver.pem", approver))
    for n in PINNED_AC_TOOLS:
        path = os.path.join(ctx.libexec, n)
        if os.path.exists(path):
            files.append(("libexec/" + n, path))
    return files


def compute_pins(ctx):
    lines = []
    for name, path in pinned_files(ctx):
        if not os.path.isfile(path):
            raise Refused("missing %s (re-run scripts/k2sign/install.sh)" % path)
        lines.append("%s  %s" % (sha256_file(path), name))
    return "\n".join(lines) + "\n"


def check_pins(ctx):
    pins_path = os.path.join(ctx.etc, "pins.sha256")
    if not os.path.isfile(pins_path):
        raise Refused("no pins.sha256 (re-run scripts/k2sign/install.sh)")
    for d in (ctx.libexec, ctx.etc):
        check_root_owned(ctx, d)
    if os.path.lexists(os.path.join(ctx.etc, APPROVERS)):
        check_root_owned(ctx, os.path.join(ctx.etc, APPROVERS))
    check_root_owned(ctx, pins_path)
    want = {}
    for line in open(pins_path).read().splitlines():
        if not line.strip():
            continue
        m = re.match(r"^([0-9a-f]{64})  (\S+)$", line)
        if not m:
            raise Refused("pins.sha256 has a bad line: %r" % line)
        want[m.group(2)] = m.group(1)
    for name, path in pinned_files(ctx):
        short = name.split("/", 1)[1]
        if name not in want:
            raise Refused("pins mismatch: %s (not pinned)" % short)
        if not os.path.isfile(path):
            raise Refused("pins mismatch: %s (missing)" % short)
        check_root_owned(ctx, path)
        if sha256_file(path) != want[name]:
            raise Refused("pins mismatch: %s" % short)
    for name in want:
        if name not in dict(pinned_files(ctx)):
            raise Refused("pins mismatch: %s (pinned but missing)" % name.split("/", 1)[1])


def check_var(ctx):
    """/var/k2sign is the signing user's alone (0700)."""
    if not os.path.isdir(ctx.var):
        raise Refused("%s is missing (run scripts/k2sign/install.sh)" % ctx.var)
    if mode_of(ctx.var) != 0o700:
        raise Refused("%s must be mode 700" % ctx.var)
    if not ctx.test and os.lstat(ctx.var).st_uid != ctx.signer.pw_uid:
        raise Refused("%s must be owned by %s" % (ctx.var, SIGNER_USER))


def load_policy(ctx):
    pol = {}
    for raw in open(os.path.join(ctx.etc, "policy")).read().splitlines():
        line = raw.split("#", 1)[0].strip()
        if not line:
            continue
        if "=" not in line:
            raise Refused("policy: bad line %r" % raw)
        k, v = (x.strip() for x in line.split("=", 1))
        if k not in POLICY_KEYS:
            raise Refused("policy: unknown key %r" % k)
        # A second line for a key would silently replace the first.
        if k in pol:
            raise Refused("policy: key %r appears twice" % k)
        pol[k] = v
    for k, v in POLICY_DEFAULTS.items():
        pol.setdefault(k, v)
    # A policy from before repo_names: the repo's one name (the strictest).
    if "repo" in pol:
        pol.setdefault("repo_names", pol["repo"])
    missing = POLICY_KEYS - set(pol)
    if missing:
        raise Refused("policy: missing %s" % ", ".join(sorted(missing)))
    parse_require(pol["require"])
    names = pol["repo_names"].split()
    for n in [pol["repo"]] + names:
        if not REPO_RE.match(n):
            raise Refused("policy: %r is not a GitHub owner/name" % n)
    if pol["repo"] not in names or len(set(names)) != len(names):
        raise Refused("policy: repo_names must list repo once, and no name twice")
    if pol["require_attest"] not in ("none", "development", "production"):
        raise Refused("policy: require_attest must be none, development or production")
    if pol["approval"] not in ("on", "off"):
        raise Refused("policy: approval must be on or off")
    if pol["image_signing"] not in ("on", "off"):
        raise Refused("policy: image_signing must be on or off")
    for k in ("session_hours", "challenge_minutes", "max_stdin_mb", "compute_receipt_max_hours"):
        if not re.match(r"^[1-9][0-9]{0,4}$", pol[k]):
            raise Refused("policy: %s must be a positive number" % k)
    for k in ("compute_argv", "compute_needs", "compute_artifacts", "compute_secret_env", "compute_dual_names",
              "compute_argv_aarch64", "compute_needs_aarch64", "compute_dual_names_aarch64"):
        if not pol[k].split():
            raise Refused("policy: %s must not be empty" % k)
    for k in ("compute_aarch64_zig_sha256", "compute_aarch64_zigbuild_sha256"):
        if not FP_RE.match(pol[k]):
            raise Refused("policy: %s must be a sha256 (64 lowercase hex)" % k)
    brand_dirs = pol["compute_brand_dirs"].split()
    for i, b in enumerate(brand_dirs):
        if not BRAND_DIR_RE.match(b) or b == "brand/k2":
            raise Refused("policy: compute_brand_dirs entry %r is not brand/<id> (brand k2 is a plan without a "
                          "brand folder)" % b)
        if b in brand_dirs[:i]:
            raise Refused("policy: compute_brand_dirs lists %s twice" % b)
    # A web-bundle manifest: one of the names k2sign checks, U2 only (the
    # relays trust the update keys, never U1), never a Windows or compute asset.
    for k in ("assets.u1", "assets.u2", "windows_assets", "compute_assets"):
        for a in pol[k].split():
            if a.startswith(WEB_MANIFEST_PREFIX) and (k != "assets.u2" or web_manifest_brand(a) is None):
                raise Refused("policy: %s may not list %s (a web-bundle manifest is web-bundle-manifest-<%s>.json, "
                              "in assets.u2 only)" % (k, a, "|".join(WEB_BRANDS)))
    apps = mac_apps(pol)
    names = [x["name"] for x in apps.values()]
    hand = pol["mac_apps_handover"].split()
    for i, n in enumerate(hand):
        if n not in names:
            raise Refused("policy: mac_apps_handover names %s, which mac_apps doesn't list" % n)
        if n in hand[:i]:
            raise Refused("policy: mac_apps_handover lists %s twice" % n)
        bid = next(x["id"] for x in apps.values() if x["name"] == n)
        if bid != K5_APP_ID:
            raise Refused("policy: mac_apps_handover may name only K5's app (%s); %s is %s" % (K5_APP_ID, n, bid))
    # A Mac update bundle or macOS daemon the asset lists name must be one the
    # signer has an evidence rule for (an Intel bundle needs mac_apps_x64).
    for k in ("assets.u1", "assets.u2", "k5_assets.u1", "k5_assets.u2"):
        for a in pol[k].split():
            if a.endswith(".app.tar.gz") and a not in apps:
                raise Refused("policy: %s lists %s, which neither mac_apps nor mac_apps_x64 makes" % (k, a))
            if a.startswith("k2-daemon-macos-") and a not in MAC_DAEMONS:
                raise Refused("policy: %s lists %s, which is not a macOS daemon the signer checks" % (k, a))
    # The Intel Mac's daemon exists only beside an app with an Intel build:
    # its k2-ptyd is checked against that app's id (mac_daemon_ptyd_id).
    for k in ("assets.u1", "assets.u2", "k5_assets.u1", "k5_assets.u2", "windows_assets", "k5_windows_assets",
              "compute_assets"):
        if MAC_DAEMON_X64 in pol[k].split() and not pol["mac_apps_x64"].split():
            raise Refused("policy: %s lists %s, but mac_apps_x64 names no app with an Intel build" % (k, MAC_DAEMON_X64))
    # successor_app: the bundle id of the app a successor note may name (by
    # id, never by its place in mac_apps). Only that app carries the
    # handover receiver. It is K5's id or unset (no note signed), never
    # another app's: a code constant, as for mac_apps_handover, so no policy
    # line can let a note name K2.
    if pol["successor_app"] and pol["successor_app"] != K5_APP_ID:
        raise Refused("policy: successor_app may be only K5's app (%s); it is %s" % (K5_APP_ID, pol["successor_app"]))
    succ = [a for a in mac_apps(pol).values() if a["id"] == pol["successor_app"]]
    if pol["successor_app"] and not succ:
        raise Refused("policy: successor_app %s is none of mac_apps' bundle ids" % pol["successor_app"])
    for n in pol["mac_apps_handover"].split():
        if not succ or n != succ[0]["name"]:
            raise Refused("policy: mac_apps_handover names %s, which is not successor_app's app (%s)"
                          % (n, succ[0]["name"] if succ else "successor_app is unset"))
    for k in ("k5_assets.u1", "k5_assets.u2", "k5_windows_assets"):
        for a in pol[k].split():
            if not ASSET_RE.match(a.replace("{version}", "0.0.0")):
                raise Refused("policy: %s lists %r, which is not an asset name" % (k, a))
    for a in pol["k5_windows_assets"].split():
        if a not in pol["k5_assets.u1"].split() + pol["k5_assets.u2"].split():
            raise Refused("policy: k5_windows_assets lists %s, which no key may sign" % a)
    for a in pol["compute_assets"].split():
        if a not in LINUX_BUILT:
            raise Refused("policy: compute_assets may list only the Linux daemons and k5-cli (not %s)" % a)
        # A file signed from compute must have been built twice, on two
        # nodes: one node alone could get anything signed.
        build, verify, _, _, dual_key = COMPUTE_PAIRS[LINUX_BUILT[a]]
        if a not in pol[dual_key].split():
            raise Refused("policy: compute asset %s is not in %s: a compute-built file is signed only "
                          "when %s reproduced %s's build byte for byte" % (a, dual_key, verify, build))
    if pol["ac.enabled"] not in ("on", "off"):
        raise Refused("policy: ac.enabled must be on or off")
    if pol["ac.enabled"] == "on":
        check_ac_policy(pol)
    return pol


GUID_RE = r"^[0-9a-fA-F]{8}(-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}$"


def check_ac_policy(pol):
    """Authenticode is on: every value it needs must be there and well formed."""
    rules = (
        ("ac.subject_o", r"^\S.*\S$"), ("ac.issuer_prefix", r"^\S.*\S$"),
        ("ac.endpoint", r"^[a-z0-9-]+\.codesigning\.azure\.net$"),
        ("ac.account", r"^[A-Za-z0-9-]{3,64}$"), ("ac.profile", r"^[A-Za-z0-9-]{3,64}$"),
        ("ac.tenant", GUID_RE), ("ac.client", GUID_RE), ("ac.tsa", r"^https?://[A-Za-z0-9./-]+$"),
        ("ac.max_per_role", r"^[1-9]$"),
    )
    for k, rx in rules:
        if not re.match(rx, pol[k]):
            raise Refused("policy: %s is not set right (%r)" % (k, pol[k]))
    ac_pinned_frpc(pol)
    ac_pinned_plugins(pol)


def allowed_assets(pol, slot, version):
    names = pol["assets." + slot].split() + pol["k5_assets." + slot].split()
    return {a.replace("{version}", version) for a in names}


def windows_assets(pol, version):
    names = pol["windows_assets"].split() + pol["k5_windows_assets"].split()
    return {a.replace("{version}", version) for a in names}


def mac_apps(pol):
    """The policy's Mac apps, {update bundle asset: app}, in policy order.
    app: name, id (bundle id), cli (k5-cli's identifier, or None), arch
    (arm64: <name>.app.tar.gz; x86_64: <name>_x64.app.tar.gz, the Intel
    Mac's build of an app policy mac_apps_x64 names, 0.47.0)."""
    apps = {}
    for entry in pol["mac_apps"].split():
        parts = entry.split(":")
        if len(parts) not in (2, 3) or not MAC_APP_NAME_RE.match(parts[0]) \
                or not all(BUNDLE_ID_RE.match(x) for x in parts[1:]):
            raise Refused("policy: mac_apps entry %r is not <name>:<bundle id>[:<k5-cli id>]" % entry)
        asset = parts[0] + ".app.tar.gz"
        if asset in apps or any(a["id"] == parts[1] for a in apps.values()):
            raise Refused("policy: mac_apps lists %s twice" % parts[0])
        apps[asset] = {"name": parts[0], "id": parts[1], "cli": parts[2] if len(parts) == 3 else None, "arch": "arm64"}
    if not apps:
        raise Refused("policy: mac_apps must list at least one app")
    by_name = {a["name"]: a for a in apps.values()}
    x64 = pol.get("mac_apps_x64", "").split()
    for i, name in enumerate(x64):
        if name not in by_name:
            raise Refused("policy: mac_apps_x64 names %s, which mac_apps doesn't list" % name)
        if name in x64[:i]:
            raise Refused("policy: mac_apps_x64 lists %s twice" % name)
        asset = name + "_x64.app.tar.gz"
        if asset in apps:
            raise Refused("policy: mac_apps_x64's %s would ship %s, which is already the update bundle of "
                          "mac_apps' %s_x64" % (name, asset, name))
        apps[asset] = dict(by_name[name], arch="x86_64")
    return apps


def b64_key_id(line):
    raw = base64.b64decode(line, validate=True)
    if len(raw) != 42 or raw[:2] != b"Ed":
        raise ValueError("not a minisign public key line")
    return raw[2:10][::-1].hex().upper()


def load_pubkeys(ctx):
    keys = {}
    for raw in open(os.path.join(ctx.etc, "pubkeys")).read().splitlines():
        line = raw.split("#", 1)[0].strip()
        if not line:
            continue
        parts = line.split()
        if len(parts) != 2 or parts[0] not in ("u1", "u2", "u3"):
            raise Refused("pubkeys: bad line %r" % raw)
        try:
            b64_key_id(parts[1])
        except Exception:
            raise Refused("pubkeys: %s is not a minisign public key line" % parts[0])
        if parts[0] in keys:
            raise Refused("pubkeys: %s listed twice" % parts[0])
        keys[parts[0]] = parts[1]
    return keys


def pinned_pubkey(ctx, slot):
    keys = load_pubkeys(ctx)
    if slot not in keys:
        if slot == "u2":
            raise Refused("no U2 public key pinned: this Mac's primary key isn't in the installed tree yet "
                          "(make it with k2sign-admin generate-u2; after the public keys land, re-run "
                          "scripts/k2sign/install.sh from that commit)")
        raise Refused("no %s public key pinned" % slot.upper())
    return keys[slot]


# ── state (one lock for every change) ──────────────────────────────────────

class Locked:
    def __init__(self, ctx):
        self.ctx = ctx

    def __enter__(self):
        path = os.path.join(self.ctx.state, ".lock")
        dfd = var_dirfd(self.ctx, "state")
        try:
            self.fd = os.open(".lock", os.O_RDWR | os.O_CREAT | FILE_FLAGS, 0o600, dir_fd=dfd)
        except OSError as e:
            raise Refused("%s: %s (a symlink is refused)" % (path, e.strerror))
        finally:
            os.close(dfd)
        try:
            check_opened(self.ctx, self.fd, path)
            self.ctx.fown(self.fd)
        except BaseException:
            os.close(self.fd)
            raise
        fcntl.flock(self.fd, fcntl.LOCK_EX)
        return self

    def __exit__(self, *a):
        fcntl.flock(self.fd, fcntl.LOCK_UN)
        os.close(self.fd)


def state_dirs(ctx):
    for d in ("challenges", "sessions", "assets", "compute", "web"):
        mkdirs(ctx, os.path.join(ctx.state, d))


def read_json(path):
    with open(path) as f:
        return json.load(f)


def last_version(ctx):
    p = os.path.join(ctx.state, "last_version")
    if not os.path.exists(p):
        return None
    v = open(p).read().strip()
    if not VERSION_RE.match(v):
        raise Refused("state/last_version is corrupt: %r" % v)
    return v


# ── release lines (maintenance releases on an older major.minor) ───────────
#
# A version's line is its major.minor. state/last_version is the highest
# version ever approved; its line is the NEWEST line, where a new version
# must be above last_version, as it always was. An older line is signed only
# once an admin has opened it as a maintenance line (k2sign-admin open-line
# <x.y> --from-tag v<x.y.z>): then a version on it must be above the last
# version approved on that line, and its release commit's base must be on
# GitHub's release/<x.y> and descend from the tag the line was opened from
# (not on main: main is the newest line's). close-line ends that.
#
# state/lines.json: {"format": 1, "lines": {"<x.y>": {"last": "<x.y.z>",
#   "maintenance": {"state": "open"|"closed", "from_tag": "v<x.y.z>",
#   "from_commit": <40 hex>, "opened": <epoch>, "opened_by": <who>,
#   "closed": <epoch>, "closed_by": <who>}, "history": [<earlier maintenance
#   records, when a closed line was opened again>]}}}
# "last" is the line's last approved version for every line but the newest
# (the newest line's is state/last_version itself). A state without
# lines.json (every signer before this) reads as no maintenance lines, and
# its last_version as the newest line's last: nothing is rewritten, and a
# signer that predates lines.json still reads last_version as before.
# The line opens, closes and restores are logged in audit/lines/<x.y>.tsv.

LINE_RE = re.compile(r"^(0|[1-9][0-9]{0,5})\.(0|[1-9][0-9]{0,5})$")
LINES_FORMAT = 1
LINE_OPENED_EVENT = "RELEASE-LINE-OPENED-BY-ADMIN"
LINE_CLOSED_EVENT = "RELEASE-LINE-CLOSED-BY-ADMIN"
ADMIN_BY_RE = re.compile(r"^[A-Za-z_][A-Za-z0-9._-]{0,31}$")


def version_line(v):
    return ".".join(v.split(".")[:2])


def line_tuple(line):
    return tuple(int(x) for x in line.split("."))


def check_line(s):
    if not LINE_RE.match(s or ""):
        raise Usage("bad release line %r (major.minor, e.g. 0.46)" % s)
    return s


def line_branch(line):
    """The GitHub branch a maintenance line's releases are pushed to."""
    return "release/" + line


def lines_path(ctx):
    return os.path.join(ctx.state, "lines.json")


def load_lines(ctx):
    """state/lines.json's lines ({} when there is none: every state from
    before release lines). Fails closed on anything malformed."""
    raw = read_var(ctx, lines_path(ctx))
    if raw is None:
        return {}
    try:
        j = json.loads(raw.decode())
    except ValueError:
        raise Refused("state/lines.json is corrupt (not JSON)")
    if not isinstance(j, dict) or j.get("format") != LINES_FORMAT or not isinstance(j.get("lines"), dict):
        raise Refused("state/lines.json is not format %d" % LINES_FORMAT)
    for line, rec in j["lines"].items():
        if not LINE_RE.match(line) or not isinstance(rec, dict):
            raise Refused("state/lines.json has a bad line %r" % line)
        last = rec.get("last")
        if last is not None and (not isinstance(last, str) or not VERSION_RE.match(last) or version_line(last) != line):
            raise Refused("state/lines.json: line %s's last version %r is not a version on it" % (line, last))
        m = rec.get("maintenance")
        if m is not None:
            if (not isinstance(m, dict) or m.get("state") not in ("open", "closed")
                    or not isinstance(m.get("from_tag"), str) or not re.match(r"^v[0-9.]+$", m["from_tag"])
                    or not FINAL_VERSION_RE.match(m["from_tag"][1:]) or version_line(m["from_tag"][1:]) != line
                    or not isinstance(m.get("from_commit"), str) or not BASE_RE.match(m["from_commit"])):
                raise Refused("state/lines.json: line %s's maintenance record is malformed" % line)
    return j["lines"]


def save_lines(ctx, lines):
    write_file(ctx, lines_path(ctx), json.dumps({"format": LINES_FORMAT, "lines": lines}, sort_keys=True, indent=1) + "\n")


def vmax(*vs):
    vs = [v for v in vs if v is not None]
    return max(vs, key=vtuple) if vs else None


def line_last(ctx, line, lines=None, glast=None):
    """The last version approved on <line>: state/last_version on the newest
    line, else the line's record (None: nothing recorded)."""
    lines = load_lines(ctx) if lines is None else lines
    glast = last_version(ctx) if glast is None else glast
    rec = (lines.get(line) or {}).get("last")
    if glast is not None and version_line(glast) == line:
        return vmax(glast, rec)
    return rec


def line_state(ctx, version):
    """Where <version> stands among the release lines:
    line, newest (the newest line, None with no last_version), glast,
    maintenance (the line's record or None), last (what a new version must
    be above: the line's last version on a maintenance line, else
    last_version, today's rule), older (an older line not opened)."""
    glast = last_version(ctx)
    lines = load_lines(ctx)
    line = version_line(version)
    m = (lines.get(line) or {}).get("maintenance")
    newest = version_line(glast) if glast is not None else None
    st = {"line": line, "newest": newest, "glast": glast, "maintenance": m, "lines": lines, "older": False}
    if m is not None:
        # Never below the release the line was opened from.
        st["last"] = vmax(line_last(ctx, line, lines, glast), m["from_tag"][1:])
    else:
        st["last"] = glast
        st["older"] = glast is not None and line != newest and vtuple(version) < vtuple(glast)
    return st


def line_kind(st):
    if st["maintenance"] is not None:
        return "maintenance" if st["maintenance"]["state"] == "open" else "closed"
    return "older" if st["older"] else "newest"


def line_refusal(st, version, what="a new approval"):
    """Refuses <what> for <version> on a line that can't take one: a closed
    maintenance line, or an older line no admin has opened."""
    m, line = st["maintenance"], st["line"]
    if m is not None and m["state"] != "open":
        raise Refused("release line %s was closed by an admin (%s, by %s): %s for %s is refused. To release on it "
                      "again an admin opens it again: sudo /usr/local/libexec/k2sign/k2sign-admin open-line %s "
                      "--from-tag v<x.y.z>" % (line, iso(int(m.get("closed", 0))), m.get("closed_by", "?"), what,
                                                version, line))
    if st["older"]:
        raise Refused("%s is on release line %s, older than the newest line %s (last version %s): an older line is "
                      "signed only once an admin opens it as a maintenance line: sudo "
                      "/usr/local/libexec/k2sign/k2sign-admin open-line %s --from-tag v<the release it starts from>"
                      % (version, line, st["newest"], st["glast"], line))


def admin_by():
    """Who ran the admin verb: the k2sign-admin wrapper passes sudo's
    SUDO_USER (sudo sets it; the caller can't). Only for the audit log."""
    who = os.environ.get("K2SIGN_SUDO_USER", "")
    if who and ADMIN_BY_RE.match(who):
        return who
    try:
        who = os.getlogin()
        if ADMIN_BY_RE.match(who):
            return who
    except OSError:
        pass
    return "uid %d" % os.geteuid()


def audit_line(ctx, line, event, tag="", commit="", detail=""):
    path = os.path.join(ctx.audit_dir, "lines", line + ".tsv")
    clean = lambda s: str(s).replace("\t", "\\t").replace("\n", " ")
    text = "\t".join(clean(x) for x in (iso(ctx.now()), event, line, tag, commit, detail)) + "\n"
    append_text(ctx, path, text, header="time\tevent\tline\ttag\tcommit\tdetail")


def session_path(ctx, version):
    return os.path.join(ctx.state, "sessions", version + ".json")


def load_session(ctx, version):
    p = session_path(ctx, version)
    return read_json(p) if os.path.exists(p) else None


# A note approval: an approval whose asset list is k2-successor.json alone.
# Its base_commit field carries the first 40 hex of the note's sha256 (the
# bytes signed, in the challenge and in a signed approval's payload alike),
# it names a released version, and it opens a session of its own beside the
# release's (sessions/<version>.note.json): one signature, of those bytes.
def is_note_approval(assets):
    return list(assets) == [SUCCESSOR_ASSET]


def note_session_path(ctx, version):
    return os.path.join(ctx.state, "sessions", version + ".note.json")


def load_note_session(ctx, version):
    p = note_session_path(ctx, version)
    return read_json(p) if os.path.exists(p) else None


def audit(ctx, version, event, slot="", asset="", sha="", key_id="", tc="", detail=""):
    path = os.path.join(ctx.audit_dir, version, "signatures.tsv")
    clean = lambda s: str(s).replace("\t", "\\t").replace("\n", " ")
    line = "\t".join(clean(x) for x in (iso(ctx.now()), event, slot, asset, sha, key_id, tc, detail)) + "\n"
    append_text(ctx, path, line, header="time\tevent\tslot\tasset\tsha256\tkey_id\ttrusted_comment\tdetail")


# ── minisign ───────────────────────────────────────────────────────────────

def keyfiles(ctx, slot):
    return os.path.join(ctx.keys, slot + ".key"), os.path.join(ctx.keys, slot + ".pw")


def check_keyfiles(ctx, slot):
    if not os.path.isdir(ctx.keys) or mode_of(ctx.keys) != 0o700:
        raise Refused("%s must exist with mode 700" % ctx.keys)
    key, pw = keyfiles(ctx, slot)
    for p in (key, pw):
        if not os.path.isfile(p):
            raise Refused("%s key not installed: %s missing (%s)" % (
                slot.upper(), os.path.basename(p),
                "k2sign-admin generate-u2" if slot == "u2" else "k2sign-admin import u1 <key file>"))
        if mode_of(p) != 0o600:
            raise Refused("%s must be mode 600" % p)
    return key, pw


def minisign_version(ctx):
    rc, out, err = run([ctx.minisign, "-v"])
    m = re.match(rb"^minisign ([0-9]+)\.([0-9]+)", out + err)
    if rc != 0 or not m:
        raise Refused("the pinned minisign does not run")
    if (int(m.group(1)), int(m.group(2))) < (0, 11):
        raise Refused("the pinned minisign is older than 0.11")
    return "%s.%s" % (m.group(1).decode(), m.group(2).decode())


def sig_algo(sig_text):
    lines = sig_text.splitlines()
    if len(lines) < 4 or not lines[0].startswith("untrusted comment:"):
        raise Refused("minisign wrote something that is not a signature")
    return base64.b64decode(lines[1])[:2].decode("latin-1"), b64_key_id_sig(lines[1])


def b64_key_id_sig(line):
    raw = base64.b64decode(line)
    return raw[2:10][::-1].hex().upper()


def minisign_sign(ctx, slot, path, tc):
    key, pw = check_keyfiles(ctx, slot)
    uc = "signature from tauri secret key" if slot == "u1" else "signature from K2 update key"
    sig = path + ".minisig"
    with open(pw, "rb") as pwf:
        rc, out, err = run([ctx.minisign, "-S", "-s", key, "-m", path, "-x", sig, "-c", uc, "-t", tc], stdin=pwf)
    if rc != 0 or not os.path.isfile(sig):
        raise Refused("minisign could not sign with %s (%s)" % (slot.upper(), err.decode(errors="replace").strip()[:200]))
    text = open(sig).read()
    os.unlink(sig)
    return text


def minisign_verify(ctx, pub, path, sig_text):
    sigf = path + ".verify.minisig"
    write_file(ctx, sigf, sig_text)
    try:
        rc, out, err = run([ctx.minisign, "-V", "-P", pub, "-m", path, "-x", sigf, "-Q"])
    finally:
        os.unlink(sigf)
    if rc != 0:
        return None
    return out.decode().strip().splitlines()[-1] if out.strip() else ""


def tc_file_name(asset):
    """The file: field of an asset's trusted comment: the name the file is
    fetched under. The asset name itself, except a web-bundle manifest,
    which the relays fetch as manifest.json (k2-connect PR #86): its asset
    name (web-bundle-manifest-<brand>.json) is what the approval names."""
    return WEB_PUBLISHED_NAME if web_manifest_brand(asset) is not None else asset


def sign_and_check(ctx, slot, path, asset, version):
    """Sign `path` with `slot`, then verify with the PINNED key, the way installs check."""
    ts = "timestamp:%d" % ctx.now()
    f = tc_file_name(asset)
    tc = "%s\tfile:%s" % (ts, f) if slot == "u1" else "%s\tfile:%s\tversion:%s" % (ts, f, version)
    text = minisign_sign(ctx, slot, path, tc)
    algo, key_id = sig_algo(text)
    pub = pinned_pubkey(ctx, slot)
    want_id = b64_key_id(pub)
    if algo != "ED":
        raise Refused("%s: the %s signature is not prehashed (%r)" % (asset, slot.upper(), algo))
    if key_id != want_id:
        raise Refused("%s: signed by key %s, but the pinned %s key is %s" % (asset, key_id, slot.upper(), want_id))
    got = minisign_verify(ctx, pub, path, text)
    if got is None:
        raise Refused("%s: the new %s signature does not verify with the pinned key %s" % (asset, slot.upper(), want_id))
    if got != tc:
        raise Refused("%s: trusted comment round-trip mismatch" % asset)
    return text, key_id, tc


# ── evidence (S3 is not built yet) ─────────────────────────────────────────

def run_env(argv, env, stdin=None, timeout=TOOL_TIMEOUT):
    """run() with a given (fixed) environment."""
    if not os.path.isabs(argv[0]):
        raise Refused("internal: refusing to run a tool by a relative name: %s" % argv[0])
    try:
        p = subprocess.run(argv, stdin=stdin, stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=env, cwd="/", timeout=timeout)
    except subprocess.TimeoutExpired:
        raise Refused("%s took longer than %d s" % (os.path.basename(argv[0]), timeout))
    return p.returncode, p.stdout, p.stderr


def first_line(b, n=200):
    t = b.decode(errors="replace").strip() if isinstance(b, bytes) else str(b).strip()
    return (t.splitlines() or [""])[0][:n]


# ── evidence (S3): the per-file checks the signer runs itself (prd §4.5) ───
#
# The approval says "Rosson wants <version> signed now"; these say "these
# bytes are <version>'s files". Every piece of evidence is gathered here,
# as the signing user, from GitHub (its own read-only token, /usr/bin/curl
# with the system trust store, the pinned gh) or from the bytes that came in
# on stdin. Nothing from the caller's checkout, environment or tools counts.

def gh_token(ctx):
    p = os.path.join(ctx.var, "gh", "token")
    if not os.path.isfile(p):
        raise Refused("no GitHub token for the signer (sudo /usr/local/libexec/k2sign/k2sign-admin set-gh-token)")
    if mode_of(p) != 0o600:
        raise Refused("%s must be mode 600" % p)
    t = open(p).read().strip()
    if not TOKEN_RE.match(t):
        raise Refused("the signer's saved GitHub token is malformed (set it again)")
    return t


def _gh_get(ctx, pol, path):
    """One GET <github_api><path> with the signer's token: (rc, out, err).
    Never follows a redirect (no -L): a moved repo answers 301, below."""
    api = ctx.github_api(pol)
    tok = gh_token(ctx)
    with Scratch(ctx) as d:
        hdr = os.path.join(d, "headers")
        # Headers from a 0600 file, so the token is never on argv.
        write_file(ctx, hdr, "Authorization: Bearer %s\nAccept: application/vnd.github+json\n"
                             "X-GitHub-Api-Version: 2022-11-28\nUser-Agent: k2sign\n" % tok)
        proto = "=http" if api.startswith("http://") else "=https"
        return run(["/usr/bin/curl", "-sS", "--fail-with-body", "--proto", proto, "--max-time", "60",
                    "--max-filesize", "20000000", "-H", "@" + hdr, api + path])


REPO_NAME_RE = re.compile(r"^[A-Za-z0-9_.-]{1,100}/[A-Za-z0-9_.-]{1,100}$")


def moved_repo_name(ctx, pol, moved):
    """The name a moved repo has now, or None. GitHub's 301 for a renamed or
    transferred repo names it by id only (<api>/repositories/<id>/...); one
    more read of /repositories/<id> says its full_name. Only to name it in
    the refusal: nothing is read from the new place."""
    m = re.search(r"/repositories/([0-9]{1,15})(?:[/?#]|$)", str(moved.get("url") or ""))
    if not m:
        return None
    rc, out, _ = _gh_get(ctx, pol, "/repositories/" + m.group(1))
    if rc != 0:
        return None
    try:
        name = json.loads(out).get("full_name")
    except (ValueError, AttributeError):
        return None
    return name if isinstance(name, str) and REPO_NAME_RE.match(name) else None


def gh_api(ctx, pol, path, missing=None):
    """GET <github_api><path> with the signer's token; JSON or a refusal."""
    rc, out, err = _gh_get(ctx, pol, path)
    if rc != 0:
        if missing and b'"Not Found"' in out:
            raise Refused(missing)
        raise Refused("GitHub API %s failed: %s" % (path, first_line(err or out)))
    try:
        j = json.loads(out)
    except ValueError:
        raise Refused("GitHub API %s did not return JSON" % path)
    if isinstance(j, dict) and j.get("message") == "Moved Permanently":
        # The policy names the repo the approvals bind; a redirect is never
        # followed to read another (the move is a policy change, re-installed).
        new = moved_repo_name(ctx, pol, j)
        if new:
            known = new in pol.get("repo_names", pol["repo"]).split()
            raise Refused("GitHub API %s: the repo %s moved to %s: set the policy's repo to %s%s, re-run "
                          "install.sh, and set-gh-token with a token that reaches %s"
                          % (path, pol["repo"], new, new,
                             "" if known else " (it is NOT one of the policy's repo_names: add it only if "
                                              "this is the move you expect)", new))
        raise Refused("GitHub API %s: the repo moved (GitHub says %s): set the policy's repo to the repo's "
                      "new name (one of repo_names), re-run install.sh, and set-gh-token for the new repo"
                      % (path, str(j.get("url") or "?")[:200]))
    return j


def gh_version(ctx):
    rc, out, err = run([os.path.join(ctx.libexec, "gh"), "--version"])
    m = re.match(rb"gh version ([0-9.]+)", out)
    if rc != 0 or not m:
        raise Refused("the pinned gh does not run")
    return m.group(1).decode()


def tag_commit(ctx, pol, version):
    repo, tag = pol["repo"], "v" + version
    ref = gh_api(ctx, pol, "/repos/%s/git/ref/tags/%s" % (repo, tag), missing="no tag %s on GitHub yet" % tag)
    obj = ref.get("object") or {}
    if obj.get("type") == "tag":  # annotated tag
        obj = gh_api(ctx, pol, "/repos/%s/git/tags/%s" % (repo, obj.get("sha", ""))).get("object") or {}
    if obj.get("type") != "commit" or not BASE_RE.match(obj.get("sha") or ""):
        raise Refused("tag %s on GitHub does not point at a commit" % tag)
    return obj["sha"]


def check_release_commit(ctx, pol, version, base):
    """GitHub's tag v<x> is the base commit B, or B plus the release bump
    only; and B is on GitHub's main. Returns the tag commit T."""
    return release_commit(ctx, pol, version, base)[0]


def release_commit(ctx, pol, version, base):
    """check_release_commit's checks; returns (T, B, T's tree or None)."""
    repo = pol["repo"]
    t = tag_commit(ctx, pol, version)
    tc = gh_api(ctx, pol, "/repos/%s/commits/%s" % (repo, t))
    tree = (((tc.get("commit") or {}).get("tree")) or {}).get("sha")
    if tree is not None and not BASE_RE.match(str(tree)):
        raise Refused("GitHub says v%s's tree is %r" % (version, tree))
    parents = [p.get("sha") for p in (tc.get("parents") or [])]
    if base is None:  # approval off (soft rollback): the bump's parent is the base
        if len(parents) != 1:
            raise Refused("release commit is not base+bump (%s has %d parents)" % (t[:12], len(parents)))
        base = parents[0]
    if t != base:
        if parents != [base]:
            raise Refused("release commit is not base+bump (v%s is %s, parents %s; the approved base is %s)"
                          % (version, t[:12], ",".join(p[:12] for p in parents) or "none", base[:12]))
        cmp = gh_api(ctx, pol, "/repos/%s/compare/%s...%s" % (repo, base, t))
        files = [f.get("filename") for f in (cmp.get("files") or [])]
        allowed = set(pol["release_commit_files"].split())
        bad = sorted(f for f in files if f not in allowed)
        if bad:
            raise Refused("release commit changes non-release files: %s" % ", ".join(bad[:5]))
        if cmp.get("status") != "ahead" or cmp.get("ahead_by") != 1 or len(files) >= 300:
            raise Refused("release commit is not base+bump (compare says %s, ahead by %s)"
                          % (cmp.get("status"), cmp.get("ahead_by")))
    line = version_line(version)
    m = (load_lines(ctx).get(line) or {}).get("maintenance")
    if m is None:
        onmain = gh_api(ctx, pol, "/repos/%s/compare/%s...main" % (repo, base))
        if onmain.get("status") not in ("ahead", "identical"):
            raise Refused("base commit is not on GitHub main (%s; compare says %s)" % (base[:12], onmain.get("status")))
        return t, base, tree
    # A maintenance line (open or closed since): main is the newest line's,
    # so the base must be on the line's own branch, and descend from the tag
    # the admin opened the line from (the commit it named then, not
    # whatever the tag says now).
    branch = line_branch(line)
    onbranch = gh_api(ctx, pol, "/repos/%s/compare/%s...%s" % (repo, base, branch),
                      missing="there is no branch %s on GitHub (release line %s's releases are pushed there)"
                              % (branch, line))
    if onbranch.get("status") not in ("ahead", "identical"):
        raise Refused("base commit is not on GitHub's %s, release line %s's branch (%s; compare says %s)"
                      % (branch, line, base[:12], onbranch.get("status")))
    fromtag = gh_api(ctx, pol, "/repos/%s/compare/%s...%s" % (repo, m["from_commit"], base))
    if fromtag.get("status") not in ("ahead", "identical"):
        raise Refused("base commit does not descend from %s (%s), where release line %s was opened (%s; compare "
                      "says %s)" % (m["from_tag"], m["from_commit"][:12], line, base[:12], fromtag.get("status")))
    return t, base, tree


def gh_env(ctx, d):
    """The pinned gh's environment: the signer's own token (a read-only,
    low-value secret, visible only to this uid and root), a scratch config."""
    cfg = os.path.join(d, "ghcfg")
    mkdirs(ctx, cfg)
    env = {"PATH": SYS_PATH, "HOME": ctx.var, "LANG": "C", "GH_CONFIG_DIR": cfg, "GH_TOKEN": gh_token(ctx),
           "GH_PROMPT_DISABLED": "1", "GH_NO_UPDATE_NOTIFIER": "1", "NO_COLOR": "1"}
    if ctx.test:
        env["K2SIGN_TEST_FIXTURES"] = os.path.join(ctx.test_root, "fixtures")
    return env


def attestation_certs(out, sha):
    """[(certificate fields)] from `gh attestation verify --format json` for
    the entries whose statement names this sha256."""
    try:
        results = json.loads(out)
    except ValueError:
        raise Refused("gh's attestation output is not JSON")
    certs = []
    for r in results if isinstance(results, list) else []:
        vr = (r or {}).get("verificationResult") or {}
        subj = ((vr.get("statement") or {}).get("subject")) or []
        if any(((s or {}).get("digest") or {}).get("sha256") == sha for s in subj):
            certs.append(((vr.get("signature") or {}).get("certificate")) or {})
    return certs


def verb_gh_selfcheck(ctx, args):
    """Prove, as the signing user, what Linux signing relies on: the pinned
    gh runs, the signer's token and network reach GitHub, and gh's JSON
    carries the fields the evidence code reads. Uses cli/cli's attestation
    of the pinned gh release zip itself (no K2 release is needed)."""
    if args:
        raise Usage("gh-selfcheck")
    check_pins(ctx)
    z = os.path.join(ctx.libexec, "gh-release.zip")
    sha = sha256_file(z)
    with Scratch(ctx) as d:
        rc, out, err = run_env([os.path.join(ctx.libexec, "gh"), "attestation", "verify", z, "-R", "cli/cli",
                                "--format", "json"], gh_env(ctx, d))
    if rc != 0:
        raise Refused("gh could not verify cli/cli's attestation of its own release (token, network or gh): %s"
                      % first_line(err or out))
    certs = attestation_certs(out, sha)
    good = [c for c in certs if str(c.get("subjectAlternativeName", "")).startswith("https://github.com/cli/cli/.github/workflows/")
            and c.get("sourceRepositoryRef") and BASE_RE.match(str(c.get("sourceRepositoryDigest", "")))]
    if not good:
        raise Refused("gh's JSON lacks the fields the signer reads (subject sha256, subjectAlternativeName, "
                      "sourceRepositoryRef, sourceRepositoryDigest); tell K2: %s" % json.dumps(certs[:1])[:300])
    c = good[0]
    print(json.dumps({"ok": True, "subjectAlternativeName": c["subjectAlternativeName"],
                      "sourceRepositoryRef": c["sourceRepositoryRef"],
                      "sourceRepositoryDigest": c["sourceRepositoryDigest"]}, sort_keys=True))
    say("gh-selfcheck ok: the pinned gh, the signer's token and gh's JSON fields all work")


def repo_names(pol):
    """The repo's names, the policy's repo first: GitHub moved it
    (Alakazam-211/K2 -> AlakazamLabs/K5, a transfer and rename), and a build
    attestation names it as it was called when the workflow ran. Exactly
    the policy's repo_names, never any other."""
    return [pol["repo"]] + [n for n in pol["repo_names"].split() if n != pol["repo"]]


def check_attestation(ctx, pol, asset, version, path, sha, t, d):
    """The build attestation for these bytes, from daemon-binaries.yml at the
    tag, at commit T, under one of the repo's names: fetched and verified by
    the pinned gh, then its certificate fields and subject checked here as
    well."""
    tag = "v" + version
    names = repo_names(pol)
    idents = {n: "https://github.com/%s/%s@refs/tags/%s" % (n, pol["daemon_workflow"], tag) for n in names}
    env = gh_env(ctx, d)
    gh = os.path.join(ctx.libexec, "gh")
    argv = lambda n: [gh, "attestation", "verify", path, "-R", n, "--format", "json"]
    mine, seen, errors, name = [], [], [], None
    for n in names:
        rc, out, err = run_env(argv(n), env)
        if rc != 0:
            errors.append(first_line(err or out))
            continue
        try:
            results = json.loads(out)
        except ValueError:
            raise Refused("%s: gh's attestation output is not JSON" % asset)
        for r in results if isinstance(results, list) else []:
            vr = (r or {}).get("verificationResult") or {}
            subj = ((vr.get("statement") or {}).get("subject")) or []
            if not any(((s or {}).get("digest") or {}).get("sha256") == sha for s in subj):
                continue
            cert = ((vr.get("signature") or {}).get("certificate")) or {}
            seen.append(cert.get("subjectAlternativeName") or "?")
            if cert.get("subjectAlternativeName") == idents[n]:
                mine.append(cert)
        if mine:
            name = n
            break
    if len(errors) == len(names):
        raise Refused("%s: no build attestation for %s (%s)" % (asset, sha, errors[0]))
    if not seen:
        raise Refused("%s: no build attestation for %s" % (asset, sha))
    if not mine:
        raise Refused("%s: attestation identity is %s, want %s" % (asset, seen[0], " or ".join(idents[n] for n in names)))
    ident = idents[name]
    if not any(c.get("sourceRepositoryRef") == "refs/tags/" + tag and c.get("sourceRepositoryDigest") == t for c in mine):
        c = mine[0]
        raise Refused("%s: attestation source is %s@%s, want refs/tags/%s@%s"
                      % (asset, c.get("sourceRepositoryRef"), c.get("sourceRepositoryDigest"), tag, t))
    # Belt: gh's own policy check with the exact identity, ref and commit.
    rc, out, err = run_env(argv(name) + ["--cert-identity", ident, "--source-ref", "refs/tags/" + tag,
                                         "--source-digest", t], env)
    if rc != 0:
        raise Refused("%s: gh refuses the attestation with the exact identity (%s)" % (asset, first_line(err or out)))


def k5_problems(path, arch, version):
    """The k5 command's program (the checks scripts/lib/check-k5-cli.py runs
    at build time): a 64-bit little-endian ELF for the arch, and at least one
    K5_CLI_VERSION mark (its build.rs writes cli/k2's version, NUL-ended),
    every one of them this release's version."""
    with open(path, "rb") as f:
        b = f.read()
    problems = []
    if not (len(b) >= 20 and b[:4] == b"\x7fELF" and b[4] == 2 and b[5] == 1):
        problems.append("not an ELF64 little-endian file")
    elif struct.unpack_from("<H", b, 18)[0] != ELF_MACHINES[arch]:
        problems.append("ELF machine %d, expected %d (%s)" % (struct.unpack_from("<H", b, 18)[0], ELF_MACHINES[arch], arch))
    marks = sorted({m.decode() for m in K5_MARK_RE.findall(b)})
    if not marks:
        problems.append("carries no K5_CLI_VERSION mark")
    elif marks != [version]:
        problems.append("carries version %s, release is v%s" % (", ".join(marks), version))
    return problems


def linux_bytes_check(ctx, asset, version, path):
    """The byte checks for a Linux file: the daemon's by the pinned
    check-daemon-asset.py, k5-cli's here."""
    if asset in LINUX_K5:
        problems = k5_problems(path, LINUX_K5[asset], version)
        if problems:
            raise Refused("%s: %s" % (asset, "; ".join(problems)))
        return
    rc, out, err = run([sys.executable, "-I", os.path.join(ctx.libexec, "check-daemon-asset.py"),
                        path, LINUX_DAEMONS[asset], version])
    if rc != 0:
        msg = "; ".join((out + err).decode(errors="replace").strip().splitlines()).replace(path + ": ", "").replace(path, "the file")
        raise Refused("%s: %s" % (asset, msg[:300]))


def linux_brand_check(asset, path, want, why):
    """A Linux file carries brand <want>'s mark (crates/k2-brand's
    find_mark_in), or it is refused (0.47.3)."""
    with open(path, "rb") as f:
        mark = find_mark_in(f.read())
    if mark != want:
        raise Refused("%s carries %s, but %s: not signing"
                      % (asset, "K5_BRAND_MARK=%s" % mark if mark else "no brand mark", why))


def linux_evidence(ctx, pol, asset, version, path, session, d):
    sha = sha256_file(path)
    t = check_release_commit(ctx, pol, version, session["base_commit"] if session else None)
    linux_bytes_check(ctx, asset, version, path)
    # A K5 release's GitHub-built Linux files are K5's too (0.47.3).
    want = session_brand(pol, session)
    if want is not None:
        linux_brand_check(asset, path, want, "this release is %s (its approval names %s's Mac app)" % (want.upper(), want.upper()))
    check_attestation(ctx, pol, asset, version, path, sha, t, d)


def codesign_ok(ctx, pol, target, identifier, deep=False):
    req = '%s and identifier "%s"' % (ctx.anchor(pol), identifier)
    argv = ["/usr/bin/codesign", "--verify", "--strict"] + (["--deep"] if deep else []) + ["-R=" + req, target]
    rc, out, err = run(argv)
    return rc == 0


def app_evidence(ctx, pol, version, path, d, app):
    """<name>.app.tar.gz (K2.app.tar.gz, or another policy mac_apps entry):
    Developer ID for our team, notarized and stapled, this version, with the
    nested daemon helper and k2-ptyd signed under the app's ids, its Screen
    helper signed and locked down (screen_evidence), and, when the policy
    names one, k5-cli signed as that identifier (app_dir_evidence)."""
    tarball = app["name"] + ("_x64" if app.get("arch") == "x86_64" else "") + ".app.tar.gz"
    appdir = app["name"] + ".app"
    x = os.path.join(d, "app")
    os.mkdir(x, 0o700)
    rc, out, err = run(["/usr/bin/tar", "-xzf", path, "-C", x])
    if rc != 0:
        raise Refused("%s does not extract (%s)" % (tarball, first_line(err)))
    if sorted(os.listdir(x)) != [appdir]:
        raise Refused("%s must hold exactly %s (it holds %s)" % (tarball, appdir, ", ".join(sorted(os.listdir(x))[:5])))
    app_dir_evidence(ctx, pol, version, os.path.join(x, appdir), app, tarball)


def app_dir_evidence(ctx, pol, version, a, app, where):
    """The checks on <name>.app itself (from its update bundle, or from the
    disk image it ships in: dmg_evidence). where: that file's name."""
    import plistlib
    team = pol["apple_team"]
    name, bid = app["name"], app["id"]
    appdir = name + ".app"
    if not codesign_ok(ctx, pol, a, bid, deep=True):
        raise Refused("%s is not signed by team %s" % (appdir, team))
    # Every program in it is a thin file of this bundle's arch (the Apple
    # silicon app's one universal k5-cli allowed): scripts/lib/mac-app-arch.py's
    # rule, which the build ran before signing.
    arch = app.get("arch", "arm64")
    bad = mach_o_arch_problems(a, arch)
    if bad:
        raise Refused("%s (%s) is not all %s: %s" % (where, appdir, arch, "; ".join(bad[:4])))
    if not ctx.test_notarized():
        rc1, o1, e1 = run(["/usr/bin/stapler", "validate", a])
        rc2, o2, e2 = run(["/usr/sbin/spctl", "--assess", "-vv", "--type", "execute", a])
        if rc1 != 0 or rc2 != 0 or b"source=Notarized Developer ID" not in o2 + e2:
            raise Refused("%s is not notarized" % appdir)
    try:
        info = plistlib.load(open(os.path.join(a, "Contents", "Info.plist"), "rb"))
    except Exception:
        raise Refused("%s has no readable Info.plist" % appdir)
    got = info.get("CFBundleShortVersionString")
    if got != version:
        raise Refused("%s is %s, session is %s" % (appdir, got, version))
    helper_app = name + " Daemon.app"
    helper = os.path.join(a, "Contents", "Helpers", helper_app)
    if not os.path.isdir(helper) or not codesign_ok(ctx, pol, helper, bid + ".daemon"):
        raise Refused("%s has no %s signed by team %s" % (appdir, helper_app, team))
    ptyd = os.path.join(helper, "Contents", "MacOS", "k2-ptyd")
    if not os.path.isfile(ptyd) or not codesign_ok(ctx, pol, ptyd, bid + ".ptyd"):
        raise Refused("%s has no k2-ptyd signed by team %s" % (appdir, team))
    screen_evidence(ctx, pol, a, app)
    handover_evidence(ctx, pol, version, a, app)
    if app["cli"]:
        cli = os.path.join(a, "Contents", "MacOS", K5_CLI_EXE)
        if not os.path.isfile(cli) or not codesign_ok(ctx, pol, cli, app["cli"]):
            raise Refused("%s has no %s signed by team %s as %s" % (appdir, K5_CLI_EXE, team, app["cli"]))


def find_mark_in(b):
    """The brand id a binary's mark names, or None: crates/k2-brand's
    mark::find_mark_in exactly, as K2 0.46.20 runs it on the handover
    helper's whole file (k5_bridge/peer.rs brand_mark_in). Every whole block
    (prefix, an id of [a-z0-9-], at least one NUL, only NULs to 32 bytes)
    must name the same id (two different ids: None); a malformed or cut-off
    block is skipped; the bare prefix is no mark."""
    found, frm, n = None, 0, len(BRAND_MARK_PREFIX)
    while True:
        at = b.find(BRAND_MARK_PREFIX, frm)
        if at < 0:
            break
        frm = at + 1
        block = b[at:at + BRAND_MARK_LEN]
        if len(block) < BRAND_MARK_LEN:
            continue
        rest = block[n:]
        id_len = rest.find(b"\0")
        if id_len < 0:
            id_len = len(rest)
        ident = rest[:id_len]
        ok = (len(ident) > 0 and id_len < len(rest)
              and all(c in b"abcdefghijklmnopqrstuvwxyz0123456789-" for c in ident)
              and all(c == 0 for c in rest[id_len:]))
        if not ok:
            continue
        if found is None:
            found = ident
        elif found != ident:
            return None
    return found.decode() if found is not None else None


def read_bytes(path, what):
    """A file's bytes, or a Refused naming it (never an internal error)."""
    try:
        with open(path, "rb") as fh:
            return fh.read()
    except OSError as e:
        raise Refused("%s: cannot read %s (%s)" % (what, path, e.strerror))


def bundle_ids_ending(a, suffix, skip=None):
    """Every nested bundle under the app a (not a itself, not skip) whose
    Contents/Info.plist names a CFBundleIdentifier ending in suffix, as
    paths relative to a. An unreadable directory or Info.plist refuses."""
    import plistlib
    out, top = [], os.path.join(a, "Contents", "Info.plist")

    def unreadable(e):
        raise Refused("%s: cannot read %s (%s)" % (os.path.basename(a), e.filename, e.strerror))

    for root, dirs, files in os.walk(a, onerror=unreadable):
        if "Info.plist" not in files or os.path.basename(root) != "Contents":
            continue
        p = os.path.join(root, "Info.plist")
        if p == top or (skip and p == os.path.join(skip, "Contents", "Info.plist")) or os.path.islink(p):
            continue
        try:
            info = plistlib.loads(read_bytes(p, os.path.basename(a)))
        except Refused:
            raise
        except Exception:
            raise Refused("%s: %s is not a readable Info.plist" % (os.path.basename(a), os.path.relpath(p, a)))
        bid = info.get("CFBundleIdentifier") if isinstance(info, dict) else None
        if isinstance(bid, str) and bid.endswith(suffix):
            out.append("%s (%s)" % (os.path.relpath(os.path.dirname(root), a), bid))
    return out


def handover_evidence(ctx, pol, version, a, app):
    """<name> Handover.app: present, and locked down as K2 0.46.20 checks it,
    in an app policy mac_apps_handover names (both its bundles: the arch
    rule already holds its program to the bundle's arch); absent (no
    Handover app, no k5-handover anywhere) in every other app. The outer
    --deep check proved its signature valid and sealed in the app, and the
    app's notarization covers it."""
    import plistlib
    team = pol["apple_team"]
    appdir, h_app, h_id = app["name"] + ".app", app["name"] + " Handover.app", app["id"] + ".handover"
    carries = app["name"] in pol["mac_apps_handover"].split()
    h = os.path.join(a, "Contents", "Helpers", h_app)
    exe = os.path.join(h, "Contents", "MacOS", HANDOVER_EXE)

    def unreadable(e):
        raise Refused("%s: cannot read %s (%s)" % (appdir, e.filename, e.strerror))

    # No other receiver anywhere: by name (a "* Handover.app", a
    # k5-handover) and by bundle id (<anything>.handover). In an app that
    # carries one, everything but that one; in any other app, everything.
    for root, dirs, files in os.walk(a, onerror=unreadable):
        for n in dirs + files:
            p = os.path.join(root, n)
            if carries and p in (h, exe):
                continue
            if n.endswith(" Handover.app") or n == HANDOVER_EXE:
                if carries:
                    raise Refused("%s carries %s beside %s: the app carries one handover receiver"
                                  % (appdir, os.path.relpath(p, a), h_app))
                raise Refused("%s carries %s: only an app policy mac_apps_handover names carries the "
                              "handover's receiver" % (appdir, os.path.relpath(p, a)))
    other = bundle_ids_ending(a, ".handover", skip=h if carries else None)
    if other:
        raise Refused("%s carries a bundle with a .handover id, %s: %s" % (
            appdir, other[0], "only its own %s is one" % h_app if carries
            else "only an app policy mac_apps_handover names carries the handover's receiver"))
    if not carries:
        return
    if not os.path.isdir(h) or os.path.islink(h) or not os.path.isfile(exe) or os.path.islink(exe):
        raise Refused("%s has no %s with %s (the handover's receiver)" % (appdir, h_app, HANDOVER_EXE))
    try:
        in_macos = sorted(os.listdir(os.path.join(h, "Contents", "MacOS")))
    except OSError as e:
        raise Refused("%s: cannot read %s's Contents/MacOS (%s)" % (appdir, h_app, e.strerror))
    if in_macos != [HANDOVER_EXE]:
        raise Refused("%s's Contents/MacOS must hold %s alone (it holds %s)" % (h_app, HANDOVER_EXE, ", ".join(in_macos[:5])))
    # K2 0.46.20 reads the brand mark from the helper's whole file and
    # hands over only to a "k5" one (peer-check:brand).
    mark = find_mark_in(read_bytes(exe, appdir))
    if mark != HANDOVER_MARK:
        raise Refused("%s's %s carries %s, not K5's brand mark (%s): K2 refuses to hand over to it"
                      % (h_app, HANDOVER_EXE, "brand mark %s" % mark if mark else "no brand mark",
                         HANDOVER_MARK))
    try:
        info = plistlib.load(open(os.path.join(h, "Contents", "Info.plist"), "rb"))
    except Exception:
        raise Refused("%s has no readable Info.plist" % h_app)
    if info.get("CFBundleIdentifier") != h_id or info.get("CFBundleExecutable") != HANDOVER_EXE:
        raise Refused("%s must be %s running %s (it is %s running %s)"
                      % (h_app, h_id, HANDOVER_EXE, info.get("CFBundleIdentifier"), info.get("CFBundleExecutable")))
    if info.get("CFBundleVersion") != version or info.get("CFBundleShortVersionString") != version:
        raise Refused("%s is %s (%s), session is %s" % (h_app, info.get("CFBundleShortVersionString"),
                                                        info.get("CFBundleVersion"), version))
    if not codesign_ok(ctx, pol, h, h_id):
        raise Refused("%s has no %s signed by team %s as %s" % (appdir, h_app, team, h_id))
    rc, out, err = run(["/usr/bin/codesign", "-dv", h])
    m = re.search(rb"flags=0x[0-9a-f]+\(([^)]*)\)", out + err)
    flags = m.group(1).decode(errors="replace").split(",") if rc == 0 and m else []
    missing = [f for f in HANDOVER_FLAGS if f not in flags]
    if missing:
        raise Refused("%s is not signed with %s (flags: %s)" % (h_app, ", ".join(missing), ",".join(flags) or "none"))
    rc, out, err = run(["/usr/bin/codesign", "-d", "--entitlements", "-", "--xml", h])
    if rc != 0:
        raise Refused("cannot read %s's entitlements (%s)" % (h_app, first_line(err)))
    if b"<key>" in out:
        raise Refused("%s carries entitlements; it must carry none" % h_app)


def screen_evidence(ctx, pol, a, app):
    """<name>.app/Contents/Helpers/<name> Screen.app (K2 Screen.app for K2):
    its own bundle (id and main executable), signed by our team as
    <id>.screen, hardened runtime, none of SCREEN_FORBIDDEN. The outer
    --deep check already proved its signature valid; this proves it is ours
    and locked down."""
    import plistlib
    team = pol["apple_team"]
    appdir, screen_app, screen_id = app["name"] + ".app", app["name"] + " Screen.app", app["id"] + ".screen"
    screen = os.path.join(a, "Contents", "Helpers", screen_app)
    exe = os.path.join(screen, "Contents", "MacOS", SCREEN_EXE)
    if not os.path.isdir(screen) or not os.path.isfile(exe):
        raise Refused("%s has no %s with %s (the remote desktop helper)" % (appdir, screen_app, SCREEN_EXE))
    try:
        info = plistlib.load(open(os.path.join(screen, "Contents", "Info.plist"), "rb"))
    except Exception:
        raise Refused("%s has no readable Info.plist" % screen_app)
    if info.get("CFBundleIdentifier") != screen_id or info.get("CFBundleExecutable") != SCREEN_EXE:
        raise Refused("%s must be %s running %s (it is %s running %s)"
                      % (screen_app, screen_id, SCREEN_EXE, info.get("CFBundleIdentifier"), info.get("CFBundleExecutable")))
    if not codesign_ok(ctx, pol, screen, screen_id):
        raise Refused("%s has no %s signed by team %s as %s" % (appdir, screen_app, team, screen_id))
    rc, out, err = run(["/usr/bin/codesign", "-dv", screen])
    m = re.search(rb"flags=0x[0-9a-f]+\(([^)]*)\)", out + err)
    if rc != 0 or m is None or b"runtime" not in m.group(1).split(b","):
        raise Refused("%s is not signed with the hardened runtime" % screen_app)
    rc, out, err = run(["/usr/bin/codesign", "-d", "--entitlements", "-", "--xml", screen])
    if rc != 0:
        raise Refused("cannot read %s's entitlements (%s)" % (screen_app, first_line(err)))
    for k in SCREEN_FORBIDDEN:
        if k.encode() in out:
            raise Refused("%s carries %s" % (screen_app, k))


# The hidden entries a disk image may hold beside the app: what Finder and
# the image build write for the window. Each its own type, never a link.
DMG_HIDDEN = {".background": "dir", ".DS_Store": "file", ".VolumeIcon.icns": "file", ".fseventsd": "dir",
              ".Trashes": "dir"}
DMG_BACKGROUND_EXT = (".png", ".jpg", ".jpeg", ".tif", ".tiff")


def dmg_asset_app(pol, asset, version):
    """The mac_apps app whose disk image <name>_<version>_aarch64.dmg (its
    Apple silicon build) or <name>_<version>_x64.dmg (its Intel build, a
    mac_apps_x64 app) is, or None. (The successor note's macOS downloads:
    the bridge mounts the disk image and copies <name>.app out of it, so it
    needs its own U2 signature, file:<this name>, version:<the app's>.)"""
    for app in mac_apps(pol).values():
        suffix = "x64" if app.get("arch") == "x86_64" else "aarch64"
        if asset == "%s_%s_%s.dmg" % (app["name"], version, suffix):
            return app
    return None


def dmg_evidence(ctx, pol, asset, version, path, d, app):
    """<name>_<version>_aarch64.dmg: signed by our team, notarized and
    stapled; mounted read-only, it holds <name>.app (plus the Applications
    link and the window's hidden files, nothing else), and that app passes
    every update-bundle check (app_dir_evidence)."""
    team = pol["apple_team"]
    # The tools read the image by its name: stapler refuses a file without the
    # .dmg ending ("Stapler is incapable of working with Document files"), and the
    # signer's own copy of stdin is named "in". So every check below reads a hard
    # link named after the asset (dmg_asset_app matched it: <name>_<v>_<arch>.dmg,
    # no slash), in the signer's private directory, same bytes as the hashed file.
    if app is None or "/" in asset or not asset.endswith(".dmg"):
        raise Refused("%s is not a disk image name the policy knows" % asset)
    named = os.path.join(d, asset)
    os.link(path, named)
    path = named
    rc, out, err = run(["/usr/bin/codesign", "--verify", "--strict", "-R=" + ctx.anchor(pol), path])
    if rc != 0:
        raise Refused("%s is not signed by team %s (%s)" % (asset, team, first_line(err)))
    if not ctx.test_notarized():
        rc1, o1, e1 = run(["/usr/bin/stapler", "validate", path])
        rc2, o2, e2 = run(["/usr/sbin/spctl", "--assess", "-vv", "--type", "open", "--context",
                           "context:primary-signature", path])
        if rc1 != 0 or rc2 != 0 or b"source=Notarized Developer ID" not in o2 + e2:
            raise Refused("%s is not notarized and stapled" % asset)
    import plistlib
    mnt = os.path.join(d, "dmg")
    os.mkdir(mnt, 0o700)
    # The bridge's own flags (k5_download.rs), plus -plist to read what mounted.
    rc, out, err = run(["/usr/bin/hdiutil", "attach", "-nobrowse", "-readonly", "-noautoopen", "-mountpoint", mnt,
                        "-plist", path])
    if rc != 0:
        raise Refused("%s does not mount (%s)" % (asset, first_line(err)))
    try:
        try:
            points = [e.get("mount-point") for e in plistlib.loads(out).get("system-entities", []) if e.get("mount-point")]
        except Exception:
            raise Refused("%s: hdiutil attach's answer is not readable" % asset)
        if [os.path.realpath(p) for p in points] != [os.path.realpath(mnt)]:
            raise Refused("%s mounted %d volumes (%s), not exactly one at the signer's mount point"
                          % (asset, len(points), ", ".join(points[:3])))
        appdir = app["name"] + ".app"
        extra = []
        for e in sorted(os.listdir(mnt)):
            full = os.path.join(mnt, e)
            if e == appdir and os.path.isdir(full) and not os.path.islink(full):
                continue
            if e == "Applications" and os.path.islink(full) and os.readlink(full) == "/Applications":
                continue
            if e in DMG_HIDDEN and not os.path.islink(full) and \
                    (os.path.isdir(full) if DMG_HIDDEN[e] == "dir" else os.path.isfile(full)):
                if e == ".background" and any(
                        os.path.islink(os.path.join(full, f)) or not os.path.isfile(os.path.join(full, f))
                        or not f.lower().endswith(DMG_BACKGROUND_EXT) for f in os.listdir(full)):
                    extra.append(e + " (only image files)")
                continue
            extra.append(e)
        if extra:
            raise Refused("%s holds %s besides %s, the Applications link and the window's own hidden files"
                          % (asset, ", ".join(extra[:5]), appdir))
        if not os.path.isdir(os.path.join(mnt, appdir)):
            raise Refused("%s holds no %s" % (asset, appdir))
        app_dir_evidence(ctx, pol, version, os.path.join(mnt, appdir), app, asset)
    finally:
        rc, out, err = run(["/usr/bin/hdiutil", "detach", mnt])
        if rc != 0:
            rc, out, err = run(["/usr/bin/hdiutil", "detach", "-force", mnt])
        if rc != 0:
            audit(ctx, version, "DMG-DETACH-FAILED", "u2", asset, "", detail=first_line(err))
            raise Refused("%s: the disk image did not detach from %s (%s); nothing was signed" % (asset, mnt, first_line(err)))


MH_MAGIC_64 = b"\xcf\xfa\xed\xfe"
FAT_MAGIC = b"\xca\xfe\xba\xbe"
FAT_MAGIC_64 = b"\xca\xfe\xba\xbf"
CPU_ARM64 = 0x0100000C
CPU_X86_64 = 0x01000007
MACHO_CPU = {"aarch64": CPU_ARM64, "arm64": CPU_ARM64, "x86_64": CPU_X86_64}
MACHO_CPU_NAME = {CPU_ARM64: "arm64", CPU_X86_64: "x86_64"}
# The one subtype each CPU may carry: arm64 ALL (not arm64e) and x86_64 ALL
# (not x86_64h, Haswell and later only, which an older Intel Mac can't run).
# The top byte holds capability bits (LIB64 on x86_64 executables): masked.
MACHO_SUBTYPE = {CPU_ARM64: 0, CPU_X86_64: 3}
MACHO_SUBTYPE_MASK = 0x00FFFFFF
# The one universal file the Apple silicon app may carry (the k5 command
# program, arm64 + x86_64 since 0.46.15): exactly these two slices. The
# Intel app has none. A code constant, never a policy line (Steward 12-03).
ARM64_UNIVERSAL_OK = ("Contents/MacOS/k5-cli",)
ARM64_UNIVERSAL_SLICES = [(CPU_X86_64, 3), (CPU_ARM64, 0)]


def macho_cpu(b, at, cpu):
    """A thin 64-bit Mach-O header at b[at:] for cpu, with its one subtype."""
    return (b[at:at + 4] == MH_MAGIC_64 and len(b) >= at + 32
            and struct.unpack_from("<I", b, at + 4)[0] == cpu
            and struct.unpack_from("<I", b, at + 8)[0] & MACHO_SUBTYPE_MASK == MACHO_SUBTYPE[cpu])


def macho_arm64(b, at):
    return macho_cpu(b, at, CPU_ARM64)


def macho_slice_name(cpu, sub):
    name = MACHO_CPU_NAME.get(cpu, hex(cpu))
    if cpu in MACHO_SUBTYPE and sub & MACHO_SUBTYPE_MASK != MACHO_SUBTYPE[cpu]:
        name += " subtype %d" % (sub & MACHO_SUBTYPE_MASK)
    return name


def mach_o_arch_problems(app, arch):
    """Every Mach-O under app (symlinks not followed) is a thin 64-bit file of
    arch and its one subtype. Every 0xCAFEBABE / 0xCAFEBABF file is a
    universal file, whatever its slice count (no app of ours ships a Java
    class file): refused, except ARM64_UNIVERSAL_OK in an arm64 app with
    exactly ARM64_UNIVERSAL_SLICES. A big-endian Mach-O (0xFEEDFACF /
    0xFEEDFACE) is refused. An unreadable directory or file refuses. The same
    rule as scripts/lib/mac-app-arch.py (a test holds the two equal).
    Returns the problems, [] when none."""
    want = MACHO_CPU[arch]
    out, seen = [], 0

    def unreadable(e):
        raise Refused("%s: cannot read %s (%s)" % (os.path.basename(app), e.filename, e.strerror))

    for root, dirs, files in os.walk(app, onerror=unreadable):
        for f in files:
            path = os.path.join(root, f)
            if os.path.islink(path) or not os.path.isfile(path):
                continue
            rel = os.path.relpath(path, app)
            try:
                with open(path, "rb") as fh:
                    head = fh.read(8 + 32 * 8)
            except OSError as e:
                raise Refused("%s: cannot read %s (%s)" % (os.path.basename(app), rel, e.strerror))
            if head[:4] in (b"\xfe\xed\xfa\xcf", b"\xfe\xed\xfa\xce"):
                seen += 1
                out.append("%s: a big-endian Mach-O" % rel)
            elif head[:4] == MH_MAGIC_64:
                seen += 1
                if len(head) < 12:
                    out.append("%s: a truncated Mach-O" % rel)
                    continue
                cpu, sub = struct.unpack("<II", head[4:12])
                if cpu != want or sub & MACHO_SUBTYPE_MASK != MACHO_SUBTYPE[want]:
                    out.append("%s: a %s Mach-O" % (rel, macho_slice_name(cpu, sub)))
            elif head[:4] == b"\xce\xfa\xed\xfe":
                seen += 1
                out.append("%s: a 32-bit Mach-O" % rel)
            elif head[:4] in (FAT_MAGIC, FAT_MAGIC_64):
                seen += 1
                n = struct.unpack(">I", head[4:8])[0] if len(head) >= 8 else 0
                step = 20 if head[:4] == FAT_MAGIC else 32
                slices = [struct.unpack(">II", head[8 + step * i:16 + step * i]) for i in range(min(n, 8))
                          if len(head) >= 16 + step * i]
                if (arch in ("arm64", "aarch64") and rel in ARM64_UNIVERSAL_OK and head[:4] == FAT_MAGIC and n == 2
                        and sorted((c, s & MACHO_SUBTYPE_MASK) for c, s in slices) == ARM64_UNIVERSAL_SLICES):
                    continue
                shown = ", ".join(macho_slice_name(c, s) for c, s in slices) if 0 < n <= 8 else "%d slices" % n
                out.append("%s: a universal file (%s)" % (rel, shown))
    if seen == 0:
        out.append("no Mach-O at all")
    return out


# Every Mach-O header form an embedded executable could take: (byte order,
# header size). Big-endian ones are counted too, so no form hides a second
# signed program.
MACHO_HEADER_FORMS = {MH_MAGIC_64: ("<", 32), b"\xce\xfa\xed\xfe": ("<", 28),
                      b"\xfe\xed\xfa\xcf": (">", 32), b"\xfe\xed\xfa\xce": (">", 28)}


def embedded_signed_machos(b):
    """Every executable (MH_EXECUTE, of any CPU, subtype, width or byte
    order) inside b (after offset 0) whose length, read from its
    LC_CODE_SIGNATURE, gives bytes whose sha256 hex b carries (build.rs
    stores it next to the embedded k2-ptyd and k2-export), as (cputype,
    cpusubtype, bytes). A daemon embeds exactly two, both of its own CPU and
    subtype: one k2-ptyd and one k2-export (mac_daemon_evidence)."""
    found = []
    for magic, (e, hsize) in MACHO_HEADER_FORMS.items():
        i = 1
        while True:
            i = b.find(magic, i)
            if i < 0:
                break
            if len(b) >= i + hsize and struct.unpack_from(e + "I", b, i + 12)[0] == 2:  # MH_EXECUTE
                cpu, sub = struct.unpack_from(e + "II", b, i + 4)
                ncmds, sizeofcmds = struct.unpack_from(e + "II", b, i + 16)
                off, end, sig_end = i + hsize, i + hsize + sizeofcmds, None
                for _ in range(min(ncmds, 1024)):
                    if off + 8 > min(end, len(b)):
                        break
                    cmd, size = struct.unpack_from(e + "II", b, off)
                    if size < 8:
                        break
                    if cmd == 0x1D and off + 16 <= len(b):  # LC_CODE_SIGNATURE
                        dataoff, datasize = struct.unpack_from(e + "II", b, off + 8)
                        sig_end = dataoff + datasize
                    off += size
                if sig_end and 4096 < sig_end <= len(b) - i:
                    blob = b[i:i + sig_end]
                    if hashlib.sha256(blob).hexdigest().encode() in b:
                        found.append((cpu, sub, blob))
            i += 1
    return found


def mac_daemon_ptyd_id(pol, session, arch="aarch64", version=None):
    """The identifier the standalone daemon's k2-ptyd must carry: that of
    the app whose update bundle this session approved (one per session).
    The Apple silicon daemon: the app of an approved update bundle or disk
    image (a disk image counts as its app, as in check_new_session's one-app
    rule), else the policy's first app (K2's). The Intel Mac's daemon: only
    an approved Intel update bundle, never a fallback (an Intel daemon is
    tied to an app with an Intel build)."""
    apps = mac_apps(pol)
    approved = [app for asset, app in apps.items() if session is not None and asset in session["assets"]]
    if arch == "x86_64":
        # The Intel bundle itself (<name>_x64.app.tar.gz), not merely an
        # app that has one.
        x64 = pol["mac_apps_x64"].split()
        approved = [app for app in approved if app["arch"] == "x86_64"]
        if not approved:
            raise Refused("%s is signed only in a session that approves the Intel update bundle of an app with an "
                          "Intel build (mac_apps_x64: %s)" % (MAC_DAEMON_X64, " ".join(x64) or "none"))
        return approved[0]["id"] + ".ptyd"
    if session is not None:
        version = version or session.get("version")
        approved += [x for x in (dmg_asset_app(pol, a, version) for a in session["assets"]) if x]
    return (approved or list(apps.values()))[0]["id"] + ".ptyd"


def mac_daemon_evidence(ctx, pol, version, path, d, session=None, asset=MAC_DAEMON):
    """A standalone macOS daemon (MAC_DAEMONS: the Apple silicon one, and the
    Intel Mac's, 0.47.0): a thin Mach-O of its arch, exactly one build marker
    for this version and arch, and exactly two embedded signed executables
    (build.rs embeds both, with their sha256, and release builds require
    both): one k2-ptyd signed by our team as the session's app's <id>.ptyd
    (mac_daemon_ptyd_id) and one k2-export signed by our team as that app's
    <id>.export (scripts/lib/release-names.sh K2RN_ID_EXPORT), each a thin
    64-bit Mach-O of the daemon's own CPU and subtype. Each is told apart by
    its code identifier, never by its place in the file; any other signed
    executable is refused. It has no Developer ID signature of its own (A5):
    weak evidence, written down."""
    MAC_DAEMON = asset
    arch = MAC_DAEMONS[asset]
    cpu = MACHO_CPU[arch]
    # The app it belongs to first: an Intel daemon outside a session with an
    # Intel app is refused before its bytes are read.
    ptyd_id = mac_daemon_ptyd_id(pol, session, arch, version)
    if not ptyd_id.endswith(".ptyd"):
        raise Refused("%s: the k2-ptyd identifier %s does not end in .ptyd" % (MAC_DAEMON, ptyd_id))
    export_id = ptyd_id[:-len(".ptyd")] + ".export"
    b = open(path, "rb").read()
    if not macho_cpu(b, 0, cpu):
        raise Refused("%s is not an %s Mach-O (thin)" % (MAC_DAEMON, "arm64" if arch == "aarch64" else arch))
    markers = MARKER_RE.findall(b)
    want = (version.encode(), b"macos", arch.encode())
    if markers != [want]:
        raise Refused("%s must carry exactly one build marker v=%s os=macos arch=%s (found %s)"
                      % (MAC_DAEMON, version, arch, ", ".join("%s/%s/%s" % tuple(x.decode() for x in m) for m in markers) or "none"))
    # A test build (test keys, test pins, k2-core's test-util): the same list
    # as the Linux daemons', from the pinned check-daemon-asset.py.
    rc, out, err = run([sys.executable, "-I", os.path.join(ctx.libexec, "check-daemon-asset.py"), "--test-flags", path])
    if rc != 0:
        msg = "; ".join((out + err).decode(errors="replace").strip().splitlines()).replace(path + ": ", "").replace(path, "the file")
        raise Refused("%s: %s" % (MAC_DAEMON, msg[:300]))
    embedded = embedded_signed_machos(b)
    if not embedded:
        raise Refused("%s embeds no k2-ptyd (with its sha256)" % MAC_DAEMON)
    if len(embedded) > 2:
        raise Refused("%s embeds %d signed executables with their sha256 (%s); a daemon embeds exactly one k2-ptyd "
                      "and one k2-export" % (MAC_DAEMON, len(embedded), ", ".join(macho_slice_name(c, s) for c, s, _ in embedded)))
    # Which is which: by the code identifier each is signed with (our team's
    # anchor and that identifier), each written out on its own; never by
    # its place in the file.
    ptyds, exports, others = [], [], []
    for n, (ecpu, esub, ebytes) in enumerate(embedded):
        p = os.path.join(d, "embedded-%d" % n)
        write_file(ctx, p, ebytes, 0o700)
        if codesign_ok(ctx, pol, p, ptyd_id):
            ptyds.append((ecpu, esub, ebytes))
        elif codesign_ok(ctx, pol, p, export_id):
            exports.append((ecpu, esub, ebytes))
        else:
            others.append((ecpu, esub, ebytes))
    if others:
        if not ptyds:
            raise Refused("the k2-ptyd inside %s is not signed by team %s as %s"
                          % (MAC_DAEMON, pol["apple_team"], ptyd_id))
        raise Refused("the k2-export inside %s is not signed by team %s as %s"
                      % (MAC_DAEMON, pol["apple_team"], export_id))
    for what, found in (("k2-ptyd", ptyds), ("k2-export", exports)):
        if len(found) > 1:
            raise Refused("%s embeds %d %s (%s); a daemon embeds exactly one %s" % (
                MAC_DAEMON, len(found), what, ", ".join(macho_slice_name(c, s) for c, s, _ in found), what))
    for what, found in (("k2-ptyd", ptyds), ("k2-export", exports)):
        for pcpu, psub, pbytes in found:
            if pbytes[:4] != MH_MAGIC_64 or pcpu != cpu or psub & MACHO_SUBTYPE_MASK != MACHO_SUBTYPE[cpu]:
                raise Refused("the %s inside %s is a %s%s Mach-O, not %s" % (
                    what, MAC_DAEMON, macho_slice_name(pcpu, psub),
                    "" if pbytes[:4] == MH_MAGIC_64 else " (not a 64-bit little-endian)", MACHO_CPU_NAME[cpu]))
    if not ptyds:
        raise Refused("%s embeds no k2-ptyd (with its sha256)" % MAC_DAEMON)
    if not exports:
        raise Refused("%s embeds no k2-export (with its sha256)" % MAC_DAEMON)


# NSIS's first header: flags (4 bytes), then this signature; it sits on a
# 512-byte boundary after the installer stub (NSIS fileform.h).
NSIS_FIRSTHEADER_SIG = b"\xef\xbe\xad\xdeNullsoftInst"
PE_MACHINES = {0x014C: "x86", 0x8664: "x64"}


def successor_url_ok(url):
    """https on an allow-listed host (crates/k2-release-keys successor_url_allowed)."""
    if not isinstance(url, str) or not url.startswith("https://"):
        return False
    if any(c.isspace() or ord(c) < 0x20 or 0x7F <= ord(c) <= 0x9F or c == "\\" for c in url):
        return False
    rest = url[len("https://"):]
    ends = [i for i in (rest.find("/"), rest.find("?"), rest.find("#")) if i >= 0]
    end = min(ends) if ends else len(rest)
    host, path = rest[:end], rest[end:].split("?")[0].split("#")[0]
    if not host or not all(("a" <= c <= "z") or ("0" <= c <= "9") or c in ".-" for c in host):
        return False
    low = path.lower()
    if "%2e" in low or "%2f" in low or "%5c" in low or any(s in (".", "..") for s in path.split("/")):
        return False
    for entry in SUCCESSOR_URL_ALLOW:
        h, _, p = entry.partition("/")
        if host == h and path.startswith("/" + p if p else ""):
            return True
    return False


# A note must start this long after it is signed. The note is signed once per
# bridge version and can be published, withdrawn and published again with the
# same bytes, so the real window to catch a wrong note is BEFORE publishing it
# (rehearse it on one machine for minutes, withdraw, dogfood, then publish for
# everyone, 12-07). minReceiver stays absent or the note's own version,
# so a K2 that reads it keeps no floor a K5 can't meet. Was 24 h until 0.47.0.
SUCCESSOR_MIN_LEAD = 10 * 60


def successor_evidence(ctx, pol, slot, path):
    """k2-successor.json: successor_shape, then successor_note_problems
    against this signer's U2 key and the policy's Mac apps. Signed only under
    a note approval naming its sha256 (check_new_session, verb_sign)."""
    b = successor_shape(slot, path)
    problems = successor_note_problems(b, ctx.now(), b64_key_id(pinned_pubkey(ctx, "u2")), mac_apps(pol),
                                       pol["successor_app"])
    if problems:
        raise Refused("%s: %s" % (SUCCESSOR_ASSET, "; ".join(problems)))


def successor_note_problems(b, now, u2_key_id, apps, successor_id):
    """What a note may say, beyond its shape (a list of problems, empty when
    none). A K2 that verifies a note keeps its minReceiver as the handover
    floor for good, before notBefore, so nothing here may be left to trust:
      - notBefore present, at least SUCCESSOR_MIN_LEAD (10 min) after now;
      - minReceiver absent, or exactly the note's version;
      - bundleId exactly the policy's successor_app, and name that app's
        (named by id: the order of mac_apps doesn't matter);
      - every platform: a URL on the allow-list naming a file, and a
        signature by this signer's U2 key whose trusted comment is exactly
        timestamp, file:<the URL's last segment>, version:<the note's>."""
    out = []
    v = b.get("version")
    nb = b.get("notBefore")
    if isinstance(nb, bool) or not isinstance(nb, int):
        out.append("no notBefore (a note starts at least %d min after it is signed)" % (SUCCESSOR_MIN_LEAD // 60))
    elif nb < now + SUCCESSOR_MIN_LEAD:
        out.append("notBefore %d is less than %d min from now (%d)" % (nb, SUCCESSOR_MIN_LEAD // 60, now))
    if "minReceiver" in b and b["minReceiver"] != v:
        out.append("minReceiver %r is not the note's version %r (it becomes every K2's handover floor for good)"
                   % (b["minReceiver"], v))
    succ = [a for a in apps.values() if successor_id and a["id"] == successor_id]
    if not succ:
        out.append("the policy names no successor_app among its Mac apps (%r)" % (successor_id,))
    else:
        if b.get("bundleId") != successor_id:
            out.append("bundleId %r is not the policy's successor_app %s" % (b.get("bundleId"), successor_id))
        if b.get("name") != succ[0]["name"]:
            out.append("name %r is not %s (the successor_app's)" % (b.get("name"), succ[0]["name"]))
    plats = b.get("platforms")
    if not isinstance(plats, dict) or not plats:
        out.append("no platforms")
        return out
    for target, e in sorted(plats.items()):
        url = (e.get("url") or "").strip() if isinstance(e, dict) else ""
        if not successor_url_ok(url):
            out.append("platforms.%s url is not https on %s" % (target, ", ".join(SUCCESSOR_URL_ALLOW)))
            continue
        name = url.split("?", 1)[0].split("#", 1)[0].rsplit("/", 1)[-1]
        if not name or not ASSET_RE.match(name):
            out.append("platforms.%s url names no file" % target)
            continue
        try:
            sig = base64.b64decode("".join(str(e.get("signature") or "").split()), validate=True)
            lines = sig.decode("utf-8").split("\n")
            raw = base64.b64decode(lines[1], validate=True)
            kid = raw[2:10][::-1].hex().upper()
            tc = lines[2]
        except Exception:
            out.append("platforms.%s signature is not a minisign signature" % target)
            continue
        if kid != u2_key_id:
            out.append("platforms.%s signature is by %s, not this signer's U2 key %s" % (target, kid, u2_key_id))
            continue
        if len(raw) != 74 or raw[:2] != b"ED":
            out.append("platforms.%s signature is not a prehashed minisign signature" % target)
            continue
        if not re.fullmatch(r"trusted comment: timestamp:[0-9]+\tfile:%s\tversion:%s"
                            % (re.escape(name), re.escape(str(v))), tc):
            out.append("platforms.%s signature's trusted comment is not timestamp, file:%s, version:%s"
                       % (target, name, v))
    return out


def successor_shape(slot, path):
    """k2-successor.json: the exact canonical bytes of a well-formed successor
    block (sorted keys, compact, ASCII, integers only, no k2_signatures), its
    URLs https on the allow-list. U2 only. Returns the block."""
    if slot != "u2":
        raise Refused("%s is signed with U2 only" % SUCCESSOR_ASSET)
    raw = open(path, "rb").read()
    if len(raw) > 32 * 1024:
        raise Refused("%s is larger than 32 KiB" % SUCCESSOR_ASSET)
    try:
        b = json.loads(raw.decode("ascii"))
    except (UnicodeDecodeError, ValueError):
        raise Refused("%s is not ASCII JSON" % SUCCESSOR_ASSET)

    def no_floats(v):
        if isinstance(v, float):
            return False
        if isinstance(v, list):
            return all(no_floats(x) for x in v)
        if isinstance(v, dict):
            return all(no_floats(x) for x in v.values())
        return True

    if not isinstance(b, dict) or "k2_signatures" in b or not no_floats(b):
        raise Refused("%s is not a successor block (an object, integers only, no k2_signatures)" % SUCCESSOR_ASSET)
    if json.dumps(b, sort_keys=True, separators=(",", ":"), ensure_ascii=True).encode() != raw:
        raise Refused("%s is not in canonical form (scripts/successor-block.py canonical)" % SUCCESSOR_ASSET)
    for k in ("name", "version", "bundleId", "whyUrl"):
        if not isinstance(b.get(k), str) or not b[k].strip():
            raise Refused("%s has no %s" % (SUCCESSOR_ASSET, k))
    if not FINAL_VERSION_RE.match(b["version"].strip()):
        raise Refused("%s version %r is not x.y.z" % (SUCCESSOR_ASSET, b["version"]))
    r = b.get("minReceiver")
    if r is not None and (not isinstance(r, str) or not SUCCESSOR_SEMVER_RE.match(r)):
        raise Refused("%s minReceiver %r is not a version" % (SUCCESSOR_ASSET, r))
    if not successor_url_ok(b["whyUrl"].strip()):
        raise Refused("%s whyUrl is not https on %s" % (SUCCESSOR_ASSET, ", ".join(SUCCESSOR_URL_ALLOW)))
    plats = b.get("platforms")
    if not isinstance(plats, dict):
        raise Refused("%s has no platforms object" % SUCCESSOR_ASSET)
    for target, e in plats.items():
        if not isinstance(e, dict) or not successor_url_ok((e.get("url") or "").strip()):
            raise Refused("%s platforms.%s url is not https on %s" % (SUCCESSOR_ASSET, target, ", ".join(SUCCESSOR_URL_ALLOW)))
        if not isinstance(e.get("signature"), str) or not e["signature"].strip():
            raise Refused("%s platforms.%s has no signature" % (SUCCESSOR_ASSET, target))
    return b


def pe_evidence(asset, path):
    """The Windows setup: an NSIS installer (what Tauri's bundler makes for
    x64 apps: the NSIS stub itself is a 32-bit PE, so the machine type alone
    says nothing about the app; checked on K2_0.40.99_x64-setup.exe). The
    asset name is already pinned by the policy's allow-list. No independent
    evidence (A7): signable only because the approval named it."""
    with open(path, "rb") as f:
        head = f.read(64)
        if head[:2] != b"MZ" or len(head) < 64:
            raise Refused("%s is not a Windows executable" % asset)
        f.seek(struct.unpack_from("<I", head, 0x3C)[0])
        pe = f.read(6)
        if pe[:4] != b"PE\0\0":
            raise Refused("%s is not a Windows executable (no PE header)" % asset)
        machine = struct.unpack_from("<H", pe, 4)[0]
        if machine not in PE_MACHINES:
            raise Refused("%s is a PE for machine 0x%04x, not an x86 NSIS stub" % (asset, machine))
        f.seek(0)
        found, off, tail = False, 0, b""
        while not found:
            block = f.read(1 << 20)
            if not block:
                break
            buf = tail + block
            start = off - len(tail)
            i = buf.find(NSIS_FIRSTHEADER_SIG)
            while i >= 0:
                if (start + i - 4) % 512 == 0:
                    found = True
                    break
                i = buf.find(NSIS_FIRSTHEADER_SIG, i + 1)
            tail = buf[-(len(NSIS_FIRSTHEADER_SIG) + 4):]
            off += len(block)
    if not found:
        raise Refused("%s is not an NSIS installer (no NSIS header on a 512-byte boundary)" % asset)


# ── evidence (S3b): Linux files built on our own K2 Compute nodes ─────────
#
# A compute job ends with a receipt the NODE signs with its own P-256 key
# (k2-node-proto frames.rs SignedReceipt: ECDSA P-256 / SHA-256, ASN.1 DER,
# over "k2-compute-receipt-v1" 0x00 u32be(len(body)) body, where body is the
# receipt's canonical JSON). A signed receipt is self-authenticating, so the
# release user may hand it over: the signer checks it against node keys
# pinned in /usr/local/etc/k2sign/compute-pins (root-owned, set with
# k2sign-admin pin-compute-node), never against a key the caller sends.
# What the release user writes (verdict files, compute_release.py's flags)
# is never evidence here.
#
# The binding, all checked by the signer:
#   the approved base B (Touch ID) -> GitHub's tag v<x> = T (B, or B plus the
#   release files only) -> T's tree (GitHub) == the tree each receipt ran,
#   and each receipt's commit is T itself, or a commit object (sent in the
#   bundle, hashed here) whose tree is T's tree and whose only parent is B
#   (release.sh builds a preview commit with the tag's tree before Step 8.9);
#   L1 and V1 ran on two different pinned nodes, for this Mac's controller,
#   the release build command, done/exit 0, no --dirty, no --cache, no env
#   beyond the build's own; both started after this version's first
#   approval; every file in compute_dual_names is byte-identical in both
#   (V1, G12): the root helper, k2-node, the App engine and the daemon
#   itself, so every file this signer signs from compute was built twice on
#   two nodes (load_policy refuses a compute asset that isn't dual-built);
#   and the file on stdin is L1's signed artifact.
#   The receipt only digests the job's plan, so the bundle carries the plan
#   itself (S3b review H1): it must hash to the receipt's plan_digest and
#   ship nothing that changes the build (no --with, src_path, cwd, --cache,
#   extra packages; the release needs exactly, rust at the tag's pin; env
#   exactly BUILD_COMMIT/BUILD_TREE, plus BUILD_BRAND_DIR/BUILD_BRAND_TREE for
#   a folder the policy's compute_brand_dirs lists, whose tree id must be the
#   one GitHub has at the tag (0.47.3), and the CPU hints K2 adds to every
#   job (COMPUTE_CPU_HINTS, 0.47.5); the OAuth values only as the expected
#   vault secret names). Every job builds the same brand; when the approval
#   names K5's Mac app the brand must be k5, and a signed file must carry
#   that brand's mark (0.47.0-0.47.2's Linux files were K2-marked). A secret job never touches a node's shared caches
#   (no warm target, its own CARGO_HOME and sccache), so warmth must be
#   "private" (H2) and the rustc that ran must be the pin. The plan must be
#   exclusive: k2-node starts it only on an idle node and starts nothing
#   else (no tenant, no workspace) while it runs, so no other job of the
#   same workspace shares its uid while the OAuth values are in its env.

COMPUTE_PINS = "compute-pins"
COMPUTE_DOMAIN = b"k2-compute-receipt-v1"
# One build and one verify job per arch, each pair with its own command,
# needs and dual-built names in the policy. x86_64 (L1, V1) is in every
# bundle; aarch64 (L2, V2: cross-compiled on x86_64 nodes with zig) only
# when the release built it on compute. An aarch64 daemon signs from
# compute only on a registered bundle with L2 and V2; without them it
# takes the GitHub path (check_evidence).
COMPUTE_PAIRS = {
    "x86_64": ("L1", "V1", "compute_argv", "compute_needs", "compute_dual_names"),
    "aarch64": ("L2", "V2", "compute_argv_aarch64", "compute_needs_aarch64", "compute_dual_names_aarch64"),
}
COMPUTE_LABELS = ("L1", "V1", "L2", "V2")
COMPUTE_SKEW_SECS = 600
COMPUTE_BUNDLE_MAX = 4 << 20
FP_RE = re.compile(r"^[0-9a-f]{64}$")
NODE_NAME_RE = re.compile(r"^[a-z0-9][a-z0-9-]{0,31}$")
# k2-node-proto env.rs NODE_SET_VARS: names every node sets for every job
# (they are refused in --env). Every K2_* name is node-set too (--env
# refuses the prefix), except K2_JOB_CACHE, which means a --cache mount.
# BUN_INSTALL_CACHE_DIR: k2-node 0.47.6 and later (a release build's is its
# own, inside the job's folder, like its CARGO_HOME); older receipts lack it.
COMPUTE_NODE_ENV = {"HOME", "PATH", "CARGO_HOME", "RUSTUP_HOME", "CARGO_TARGET_DIR", "SCCACHE_DIR", "TMPDIR",
                    "LANG", "CI", "USER", "LOGNAME", "SHELL", "RUSTUP_TOOLCHAIN", "BUN_INSTALL_CACHE_DIR"}
JOB_CACHE_ENV = "K2_JOB_CACHE"
# The --env a release build job carries: BUILD_COMMIT and BUILD_TREE, set to
# what it built, and (0.47.3, compute-release.sh k2cr_brand_args) the brand
# it builds: BUILD_BRAND_DIR, a folder the policy's compute_brand_dirs lists,
# with BUILD_BRAND_TREE, that folder's git tree id, which must be the one
# GitHub has at the tag (check_brand_tree): a plan can't name a brand folder
# that differs from the tagged one. Both or neither; neither = brand k2.
COMPUTE_PLAN_ENV = ("BUILD_COMMIT", "BUILD_TREE", "BUILD_BRAND_DIR", "BUILD_BRAND_TREE")
COMPUTE_BRAND_ENV = ("BUILD_BRAND_DIR", "BUILD_BRAND_TREE")
# The CPU hints K2 itself adds to every job's plan env (k2-daemon
# compute_place.rs CPU_HINT_VARS, set_cpu_hints; a test keeps
# COMPUTE_CPU_HINTS_NOW equal to it): each is the job's --cpus, rounded up to
# whole CPUs. Harmless in a release build: they only say how many threads
# cargo, the test runners and OpenMP use, and every Linux file is built
# twice, on two nodes, and compared byte for byte. Taken only as K2 sets
# them: one plain number, the plan's own CPUs, and exactly the set a K2 sent
# (check_cpu_hints): the three a 0.47.6+ daemon sets, or those three with
# CARGO_BUILD_JOBS, as 0.47.5 and older daemons set them (still taken, so an
# older release's evidence verifies).
COMPUTE_CPU_HINTS = ("CARGO_BUILD_JOBS", "RUST_TEST_THREADS", "NEXTEST_TEST_THREADS", "OMP_NUM_THREADS")
COMPUTE_CPU_HINTS_RETIRED = ("CARGO_BUILD_JOBS",)
COMPUTE_CPU_HINTS_NOW = tuple(k for k in COMPUTE_CPU_HINTS if k not in COMPUTE_CPU_HINTS_RETIRED)
# The name a 0.47.6+ k2-node lists in a receipt's env_names with the CPU
# hints it set itself (k2-node-proto env.rs node_hint_names). An older
# node lists none of them, and sets CARGO_BUILD_JOBS itself when the plan
# doesn't: a plan without it needs a receipt from a node that says.
COMPUTE_NODE_HINTS_MARK = "K2_JOB_CPUS"
COMPUTE_CPU_HINT_MAX = 512
CPU_HINT_RE = re.compile(r"[1-9][0-9]{0,2}")
BRAND_DIR_RE = re.compile(r"^brand/[a-z0-9][a-z0-9-]{0,15}$")
GIT_ID_RE = re.compile(r"^[0-9a-f]{40}$")
# Every field k2-node-proto frames.rs Plan has (a test keeps the two equal).
# A field the signer doesn't know may change the build: refused.
PLAN_KEYS = {"job_id", "node_id", "workspace_id", "workspace_label", "requested_by", "argv", "env", "cwd", "limits",
             "src", "exclusive", "created_at", "needs", "artifacts", "stall_secs", "class", "session_id", "est_secs",
             "est_p90_secs", "ws_max_running", "secret_env", "tier", "cache", "src_path", "with", "submitter",
             "submitter_max_running", "packages", "git_access", "receipt_v", "gpu", "gpu_mem", "cache_commit",
             "cache_ref", "setup", "cpus_burst", "provenance", "network", "userns", "no_addr_filter", "vm"}
# Plan fields the S3b path never accepts set (each refused by name in check_plan; a GPU has its own refusal).
PLAN_KEYS_REFUSED = ("cache_commit", "cache_ref", "setup", "cpus_burst")
TOOLCHAIN_CHANNEL_RE = re.compile(r'^\s*channel\s*=\s*"([0-9A-Za-z][0-9A-Za-z.-]{0,63})"\s*$', re.M)
# The DER header of a P-256 SubjectPublicKeyInfo (k2-node-proto crypto.rs).
P256_SPKI_PREFIX = bytes.fromhex("3059301306072a8648ce3d020106082a8648ce3d030107034200")


def canonical_json(v):
    """k2-node-proto canonical.rs: sorted keys, no whitespace, serde_json's
    escaping. Only used when a receipt comes without its signed body text
    (a daemon older than S3b); the signature still has to verify."""
    if isinstance(v, dict):
        return "{" + ",".join(json.dumps(k, ensure_ascii=False) + ":" + canonical_json(v[k]) for k in sorted(v)) + "}"
    if isinstance(v, list):
        return "[" + ",".join(canonical_json(x) for x in v) + "]"
    if isinstance(v, float):
        raise Refused("a receipt holds a float; receipts carry only integers")
    return json.dumps(v, ensure_ascii=False)


def p256_spki(der):
    if len(der) != 91 or der[:26] != P256_SPKI_PREFIX or der[26] != 4:
        raise Refused("not a P-256 public key (SubjectPublicKeyInfo)")
    return der


def spki_from_pem(text):
    m = re.search(r"-----BEGIN PUBLIC KEY-----(.*?)-----END PUBLIC KEY-----", text, re.S)
    if not m:
        raise Refused("no PUBLIC KEY block")
    try:
        der = base64.b64decode("".join(m.group(1).split()), validate=True)
    except Exception:
        raise Refused("the PUBLIC KEY block is not base64")
    return p256_spki(der)


def pem_of_spki(der):
    b = base64.b64encode(der).decode()
    return "-----BEGIN PUBLIC KEY-----\n" + "\n".join(b[i:i + 64] for i in range(0, len(b), 64)) + "\n-----END PUBLIC KEY-----\n"


def receipt_signed_bytes(body):
    raw = body.encode("utf-8")
    return COMPUTE_DOMAIN + b"\0" + struct.pack(">I", len(raw)) + raw


def receipt_signature_ok(ctx, spki_der, body, sig_b64, d):
    """True when sig (base64 DER) is the node key's signature over body."""
    try:
        sig = base64.b64decode(sig_b64, validate=True)
    except Exception:
        return False
    if not sig or len(sig) > 200:
        return False
    tag = secrets.token_hex(4)
    pub, msg, sigp = (os.path.join(d, "%s.%s" % (tag, n)) for n in ("pub.pem", "msg", "sig.der"))
    write_file(ctx, pub, pem_of_spki(spki_der))
    write_file(ctx, msg, receipt_signed_bytes(body))
    write_file(ctx, sigp, sig)
    rc, out, err = run([OPENSSL, "dgst", "-sha256", "-verify", pub, "-signature", sigp, msg])
    return rc == 0 and out.strip() == b"Verified OK"


def load_compute_pins(ctx):
    """(controller fp, {node fp: (name, spki der)}) from compute-pins."""
    p = os.path.join(ctx.etc, COMPUTE_PINS)
    controller, nodes, names = None, {}, set()
    if not os.path.isfile(p):
        return controller, nodes
    for raw in open(p).read().splitlines():
        line = raw.split("#", 1)[0].strip()
        if not line:
            continue
        parts = line.split()
        if parts[0] == "controller" and len(parts) == 2 and FP_RE.match(parts[1]):
            if controller is not None:
                raise Refused("compute-pins: two controller lines")
            controller = parts[1]
        elif parts[0] == "node" and len(parts) == 4 and NODE_NAME_RE.match(parts[1]) and FP_RE.match(parts[2]):
            try:
                der = p256_spki(base64.b64decode(parts[3], validate=True))
            except Refused:
                raise Refused("compute-pins: node %s's key is not a P-256 public key" % parts[1])
            except Exception:
                raise Refused("compute-pins: node %s's key is not base64" % parts[1])
            if hashlib.sha256(der).hexdigest() != parts[2]:
                raise Refused("compute-pins: node %s's fingerprint is not its key's" % parts[1])
            if parts[2] in nodes or parts[1] in names:
                raise Refused("compute-pins: node %s listed twice" % parts[1])
            nodes[parts[2]] = (parts[1], der)
            names.add(parts[1])
        else:
            raise Refused("compute-pins: bad line %r" % raw)
    return controller, nodes


def compute_state_path(ctx, version):
    return os.path.join(ctx.state, "compute", version + ".json")


def bundle_arches(bundle):
    """The arches a bundle carries builds for: x86_64 always (L1 and V1 are
    required), aarch64 when it has an L2 or a V2 receipt."""
    recs = (bundle.get("receipts") if isinstance(bundle, dict) else None) or {}
    if not isinstance(recs, dict):
        return ["x86_64"]
    return ["x86_64"] + (["aarch64"] if "L2" in recs or "V2" in recs else [])


def compute_bundle_receipts(bundle):
    """The (label, body text, signature, plan) of every build in a bundle
    (L1 and V1, then L2 and V2 when it has aarch64); any shape problem is a
    refusal."""
    if not isinstance(bundle, dict) or bundle.get("v") != 1:
        raise Refused("the compute evidence is not a v1 bundle")
    recs = bundle.get("receipts")
    if not isinstance(recs, dict):
        raise Refused("the compute evidence has no receipts")
    out = []
    for label in (lab for arch in bundle_arches(bundle) for lab in COMPUTE_PAIRS[arch][:2]):
        r = recs.get(label)
        if r is None:
            if label in ("V1", "V2"):
                raise Refused("no %s receipt: the dual build on a second node is required for compute builds" % label)
            raise Refused("no %s receipt" % label)
        if not isinstance(r, dict) or not isinstance(r.get("signature"), str):
            raise Refused("%s: not a receipt (k2 compute receipt <job> --json)" % label)
        body = r.get("body")
        if body is None:
            if not isinstance(r.get("receipt"), dict):
                raise Refused("%s: the receipt has no body" % label)
            body = canonical_json(r["receipt"])
        if not isinstance(body, str) or len(body) > (1 << 20):
            raise Refused("%s: the receipt body is not text" % label)
        out.append((label, body, r["signature"], r.get("plan")))
    return out


def parse_commit_object(raw):
    """(sha1, tree, parents) of a git commit object's bytes."""
    sha = hashlib.sha1(b"commit %d\0" % len(raw) + raw).hexdigest()
    header = raw.split(b"\n\n", 1)[0].split(b"\n")
    if not header or not re.match(rb"^tree [0-9a-f]{40}$", header[0]):
        raise Refused("the commit object does not start with its tree")
    if sum(1 for line in header if line.startswith(b"tree ")) != 1:
        raise Refused("the commit object names more than one tree")
    parents = []
    for line in header[1:]:
        if line.startswith(b"parent "):
            if not re.match(rb"^parent [0-9a-f]{40}$", line):
                raise Refused("the commit object has a bad parent line")
            parents.append(line[7:].decode())
    return sha, header[0][5:].decode(), parents


def receipt_artifacts(label, rc):
    arts = {}
    for a in rc.get("artifacts") or []:
        if not isinstance(a, dict) or not isinstance(a.get("name"), str):
            raise Refused("%s: a receipt artifact has no name" % label)
        if a["name"] in arts:
            raise Refused("%s: the receipt lists %s twice" % (label, a["name"]))
        if not re.match(r"^[0-9a-f]{64}$", str(a.get("sha256", ""))) or not isinstance(a.get("bytes"), int):
            raise Refused("%s: the receipt's %s has no sha256 and size" % (label, a["name"]))
        arts[a["name"]] = a
    return arts


def rust_pin_at(ctx, pol, version, t):
    """The Rust channel rust-toolchain.toml pins at the tag commit T, read
    by the signer from GitHub (never from the caller's checkout)."""
    j = gh_api(ctx, pol, "/repos/%s/contents/rust-toolchain.toml?ref=%s" % (pol["repo"], t),
               missing="v%s has no rust-toolchain.toml on GitHub" % version)
    if not isinstance(j, dict) or j.get("encoding") != "base64" or not isinstance(j.get("content"), str):
        raise Refused("GitHub's rust-toolchain.toml at v%s is not a base64 file" % version)
    try:
        text = base64.b64decode("".join(j["content"].split()), validate=True).decode("utf-8")
    except Exception:
        raise Refused("GitHub's rust-toolchain.toml at v%s does not decode" % version)
    pins = TOOLCHAIN_CHANNEL_RE.findall(text)
    if len(pins) != 1:
        raise Refused("rust-toolchain.toml at v%s pins %d channels, want exactly 1" % (version, len(pins)))
    return pins[0]


def check_cpu_hints(label, plan, env, env_names):
    """The plan's CPU hints (COMPUTE_CPU_HINTS) are the ones K2 adds, or
    there are none; and the job ran with no hint its plan doesn't set. A
    refusal names the variable, never its value."""
    ran = [k for k in COMPUTE_CPU_HINTS if k in env_names and k not in env]
    if ran:
        raise Refused("%s: the job ran with %s, which its plan doesn't set" % (label, ", ".join(ran)))
    hints = [k for k in COMPUTE_CPU_HINTS if k in env]
    if not hints:
        return
    for k in hints:
        v = env[k]
        if not isinstance(v, str) or not CPU_HINT_RE.fullmatch(v) or int(v) > COMPUTE_CPU_HINT_MAX:
            raise Refused("%s: the plan's %s is not a plain number from 1 to %d" % (label, k, COMPUTE_CPU_HINT_MAX))
    # All of today's hints, with or without the retired ones (an older K2
    # set those too): never some of them.
    missing = [k for k in COMPUTE_CPU_HINTS_NOW if k not in env]
    if missing:
        raise Refused("%s: the plan sets %s without %s: K2 sets all of its CPU hints"
                      % (label, ", ".join(hints), ", ".join(missing)))
    if not any(k in env for k in COMPUTE_CPU_HINTS_RETIRED) and COMPUTE_NODE_HINTS_MARK not in env_names:
        raise Refused("%s: the plan leaves %s to the node, and its receipt doesn't list the hints the node set "
                      "(%s): a k2-node before 0.47.6 sets it itself, unrecorded. Update k2-node on the release "
                      "nodes (builders and verifiers) first"
                      % (label, ", ".join(COMPUTE_CPU_HINTS_RETIRED), COMPUTE_NODE_HINTS_MARK))
    for k in hints[1:]:
        if env[k] != env[hints[0]]:
            raise Refused("%s: the plan's %s and %s differ: K2 sets every CPU hint to the job's CPUs"
                          % (label, hints[0], k))
    limits = plan.get("limits")
    millis = limits.get("cpu_millis") if isinstance(limits, dict) else None
    if millis is None:
        return
    # compute_place.rs job_cpus: --cpus in thousandths, rounded up, at least 1.
    if type(millis) is not int or millis < 0 or int(env[hints[0]]) != max(1, (millis + 999) // 1000):
        raise Refused("%s: the plan's %s is not the job's CPUs (its limits' cpu_millis)" % (label, hints[0]))


def check_plan(label, plan, rc, pol, argv, want_needs):
    """The job's plan (H1): what it is (its digest), and that nothing in it
    changes the build beyond the release's own inputs. Returns the brand it
    builds, (BUILD_BRAND_DIR, BUILD_BRAND_TREE), or None for brand k2."""
    if not isinstance(plan, dict):
        raise Refused("%s: the evidence has no job plan (k2 compute receipt from a K2 with the S3b plan field)" % label)
    unknown = sorted(set(plan) - PLAN_KEYS)
    if unknown:
        raise Refused("%s: the plan has fields the signer doesn't know: %s" % (label, ", ".join(unknown[:5])))
    # 0.46.18's --userns and --no-addr-filter (sent only when true): a
    # release build makes no user namespaces and keeps its address filter.
    for k in ("userns", "no_addr_filter"):
        if plan.get(k) not in (None, False):
            raise Refused("%s: the plan sets %s: a release build makes no user namespaces and keeps the "
                          "node's address filter" % (label, k))
    # Protocol 12's pool microVM block (sent only when set): a release build
    # runs on our own nodes, never in a pool VM.
    if plan.get("vm") is not None:
        raise Refused("%s: the plan sets vm: a release build never runs in a pool microVM" % label)
    if "sha256:" + hashlib.sha256(canonical_json(plan).encode("utf-8")).hexdigest() != rc.get("plan_digest"):
        raise Refused("%s: the plan does not hash to the receipt's plan_digest" % label)
    if plan.get("job_id") != rc.get("job_id"):
        raise Refused("%s: the plan is for job %s, the receipt for %s" % (label, plan.get("job_id"), rc.get("job_id")))
    if plan.get("argv") != argv:
        raise Refused("%s: the plan's command is not the release build command" % label)
    if plan.get("with"):
        raise Refused("%s: the plan ships --with repos (%s): they would lay other code into the build"
                      % (label, ", ".join(str((w or {}).get("path")) for w in plan["with"])[:200]))
    if plan.get("src_path") is not None:
        raise Refused("%s: the plan has a --with layout (src_path %r)" % (label, plan["src_path"]))
    if plan.get("cwd") is not None:
        raise Refused("%s: the plan runs in another folder (cwd %r)" % (label, plan["cwd"]))
    if plan.get("cache") is not None:
        raise Refused("%s: the plan mounts a --cache (%r)" % (label, plan["cache"]))
    for k in PLAN_KEYS_REFUSED:
        if plan.get(k) not in (None, []):
            raise Refused("%s: the plan sets %s: a cache generation, a setup snapshot or idle cores are not "
                          "part of a release build on this signer" % (label, k))
    if plan.get("receipt_v") is not None:
        raise Refused("%s: the plan asks for receipt v%r: this signer checks v1 receipts only (the S3b path; "
                      "receipt v2 is k2-signer's, docs/ci-formats-v1.md)" % (label, plan["receipt_v"]))
    if plan.get("gpu") is not None or plan.get("gpu_mem") is not None:
        raise Refused("%s: the plan asks for a GPU (--gpu): the release build never does" % label)
    if plan.get("exclusive") is not True:
        raise Refused("%s: the job was not exclusive: other jobs (its own workspace's too) could run beside it on the "
                      "node, as its uid, while the OAuth values were in its env (k2 compute run --exclusive)" % label)
    src, rsrc = plan.get("src"), rc.get("src") or {}
    if not isinstance(src, dict) or src.get("commit") != rsrc.get("commit") or src.get("dirty") is not None:
        raise Refused("%s: the plan's source is not the commit the receipt ran, clean" % label)
    want_env = {"BUILD_COMMIT": rsrc.get("commit"), "BUILD_TREE": rsrc.get("tree")}
    got = plan.get("env") if isinstance(plan.get("env"), dict) else {}
    extra = sorted(set(got) - set(COMPUTE_PLAN_ENV) - set(COMPUTE_CPU_HINTS))
    if extra:
        raise Refused("%s: the plan sets env the release build doesn't: %s" % (label, ", ".join(extra[:5])))
    check_cpu_hints(label, plan, got, [str(n) for n in (rc.get("env_names") or [])])
    brand = None
    named = [k for k in COMPUTE_BRAND_ENV if k in got]
    if named:
        if len(named) != len(COMPUTE_BRAND_ENV):
            raise Refused("%s: the plan names %s alone: a brand folder comes with its tree id "
                          "(BUILD_BRAND_DIR and BUILD_BRAND_TREE)" % (label, named[0]))
        bdir, btree = got["BUILD_BRAND_DIR"], got["BUILD_BRAND_TREE"]
        if not isinstance(bdir, str) or bdir not in pol["compute_brand_dirs"].split():
            raise Refused("%s: the plan builds brand folder %r, which the policy's compute_brand_dirs (%s) doesn't list"
                          % (label, bdir, pol["compute_brand_dirs"] or "none"))
        if not isinstance(btree, str) or not GIT_ID_RE.match(btree):
            raise Refused("%s: the plan's BUILD_BRAND_TREE %r is not a git tree id" % (label, btree))
        brand = (bdir, btree)
    if {k: v for k, v in got.items() if k not in COMPUTE_BRAND_ENV + COMPUTE_CPU_HINTS} != want_env:
        raise Refused("%s: the plan's BUILD_COMMIT/BUILD_TREE are not the commit and tree it ran" % label)
    needs = plan.get("needs") or []
    if not isinstance(needs, list) or sorted(needs) != sorted(want_needs) or len(set(needs)) != len(needs):
        raise Refused("%s: the plan needs %s, the release build needs %s" % (label, " ".join(map(str, needs)), " ".join(want_needs)))
    pkgs = plan.get("packages") or []
    want_pkgs = sorted(n[4:] for n in want_needs if n.startswith("sys:"))
    if pkgs and pkgs != want_pkgs:
        raise Refused("%s: the plan installs packages beyond the release needs: %s" % (label, " ".join(map(str, pkgs))[:200]))
    if (plan.get("artifacts") or []) != pol["compute_artifacts"].split():
        raise Refused("%s: the plan collects %s, not %s" % (label, plan.get("artifacts"), pol["compute_artifacts"]))
    req, opt = set(pol["compute_secret_env"].split()), set(pol["compute_secret_env_optional"].split())
    sec = plan.get("secret_env") or []
    if sec != (rc.get("secret_env") or []) or len(set(sec)) != len(sec):
        raise Refused("%s: the plan's vault secrets are not the receipt's" % label)
    if not req <= set(sec):
        raise Refused("%s: the job did not get the OAuth values from the vault (secret_env lacks %s): an env-mode or "
                      "placeholder build shares the node's caches and never ships" % (label, ", ".join(sorted(req - set(sec)))))
    if not set(sec) <= req | opt:
        raise Refused("%s: the job got vault secrets the release build doesn't use: %s" % (label, ", ".join(sorted(set(sec) - req - opt))))
    return brand


def check_brand_tree(ctx, pol, version, t, bdir, btree):
    """The brand folder a plan names is the tagged one: GitHub's tree id for
    <bdir> at the tag commit t (read by the signer, never from the caller's
    checkout) must be the plan's BUILD_BRAND_TREE."""
    parent, name = bdir.rsplit("/", 1)
    j = gh_api(ctx, pol, "/repos/%s/contents/%s?ref=%s" % (pol["repo"], parent, t),
               missing="v%s has no %s folder on GitHub" % (version, parent))
    if not isinstance(j, list):
        raise Refused("GitHub's %s at v%s is not a folder" % (parent, version))
    hits = [e for e in j if isinstance(e, dict) and e.get("name") == name]
    if len(hits) != 1 or hits[0].get("type") != "dir":
        raise Refused("v%s has no %s folder on GitHub: the plan builds a brand the tag doesn't have" % (version, bdir))
    if hits[0].get("sha") != btree:
        raise Refused("the plan builds %s at tree %s…, but v%s's %s is %s…: not the tagged brand folder"
                      % (bdir, btree[:12], version, bdir, str(hits[0].get("sha"))[:12]))


# From 0.47.0 every release is K5 (K2's last is 0.46.20; release.sh refuses
# a brand-k2 release of 0.47.0+): every Linux daemon and k5-cli, and every
# standalone macOS daemon, the signer signs for such a version must carry
# K5_BRAND_MARK=k5. Taken from the VERSION, never from the session's asset
# list, so a Linux-only session (a deferred Linux leg added later) is held
# to it too (Steward 12-09, before 0.47.3's Linux leg).
BRAND_FROM_VERSION = ((0, 47, 0), "k5")
VERSION_BRAND_ASSETS = set(LINUX_BUILT) | set(MAC_DAEMONS)


def version_brand(version):
    """The brand every daemon and k5-cli of <version> must carry, or None
    (before 0.47.0, or not a plain x.y.z)."""
    m = re.match(r"^v?([0-9]+)\.([0-9]+)\.([0-9]+)(?:-rc\.[1-9][0-9]*)?$", str(version))
    if not m:
        return None
    return BRAND_FROM_VERSION[1] if tuple(int(x) for x in m.groups()) >= BRAND_FROM_VERSION[0] else None


def version_brand_check(asset, version, path):
    """The version rule (above) for one file the signer is asked to sign."""
    want = version_brand(version)
    if want is None or asset not in VERSION_BRAND_ASSETS:
        return
    linux_brand_check(asset, path, want, "%s is %s (%d.%d.%d and above): every daemon and k5-cli carries "
                      "K5_BRAND_MARK=%s" % (version, want.upper(), BRAND_FROM_VERSION[0][0], BRAND_FROM_VERSION[0][1],
                                            BRAND_FROM_VERSION[0][2], want))


def session_brand(pol, session):
    """The brand a release's Linux builds must be, from the approval: "k5"
    when it names K5's Mac app (K5.app.tar.gz or its Intel bundle), else
    None (no requirement: a K2 release, or no session)."""
    if session is None:
        return None
    apps = mac_apps(pol)
    if any(apps.get(a, {}).get("id") == K5_APP_ID for a in session.get("assets") or []):
        return HANDOVER_MARK
    return None


def check_cross_build_info(label, bundle, arts, pol):
    """An aarch64 build (L2, V2) is cross-compiled with zig and
    cargo-zigbuild, which the signer trusts only by hash (Steward 11-11):
    the bundle carries the job's build-info.json, whose bytes must be the
    dist/build-info.json in the job's node-signed receipt, and which must
    record the zig tarball and cargo-zigbuild crate the policy pins."""
    bi = (bundle.get("build_info") or {}).get(label) if isinstance(bundle.get("build_info") or {}, dict) else None
    if not isinstance(bi, str):
        raise Refused("%s: the evidence has no build-info.json (the cross toolchain hashes): compute_release.py "
                      "evidence-bundle from a release.sh that keeps it" % label)
    raw = bi.encode("utf-8")
    a = arts.get("dist/build-info.json")
    if a is None:
        raise Refused("%s: the signed receipt lists no dist/build-info.json" % label)
    if hashlib.sha256(raw).hexdigest() != a["sha256"] or len(raw) != a["bytes"]:
        raise Refused("%s: the evidence's build-info.json is not the one in its signed receipt" % label)
    try:
        info = json.loads(bi)
    except ValueError:
        raise Refused("%s: build-info.json is not JSON" % label)
    cross = info.get("cross") if isinstance(info, dict) else None
    if not isinstance(cross, dict) or not cross.get("zig_tarball_sha256") or not cross.get("cargo_zigbuild_crate_sha256"):
        raise Refused("%s: build-info.json records no cross toolchain hashes: an aarch64 daemon from compute is signed "
                      "only when it was built with the hash-pinned zig and cargo-zigbuild" % label)
    for key, pkey, what in (("zig_tarball_sha256", "compute_aarch64_zig_sha256", "zig tarball"),
                            ("cargo_zigbuild_crate_sha256", "compute_aarch64_zigbuild_sha256", "cargo-zigbuild crate")):
        got = str(cross.get(key))
        if got != pol[pkey]:
            raise Refused("%s: %s sha256 %s… is not the policy's %s…" % (label, what, got[:12], pol[pkey][:12]))
    return {"zig_tarball_sha256": pol["compute_aarch64_zig_sha256"],
            "cargo_zigbuild_crate_sha256": pol["compute_aarch64_zigbuild_sha256"]}


def rehearsal_target(bundle):
    """compute-rehearse: no tag yet, so L1's own commit, tree and rustc
    stand in for the tag's (V1 must match them); every other check runs."""
    recs = compute_bundle_receipts(bundle)
    try:
        l1 = json.loads(recs[0][1])
    except ValueError:
        raise Refused("L1: the receipt body is not JSON")
    src = (l1.get("src") if isinstance(l1, dict) else None) or {}
    commit, tree = str(src.get("commit", "")), str(src.get("tree", ""))
    if not BASE_RE.match(commit) or not BASE_RE.match(tree):
        raise Refused("L1: the receipt names no source commit and tree")
    rustc = str((l1.get("tools_used") or {}).get("rustc") or "")
    if not re.match(r"^[0-9A-Za-z][0-9A-Za-z.-]{0,63}$", rustc):
        raise Refused("L1: the receipt names no rustc it ran")
    return commit, tree, rustc


def compute_check(ctx, pol, version, session, bundle, d, asset=None, path=None, rehearse=False):
    """Every S3b condition (header above). Returns a summary for the state
    file and the audit log; refuses with the first failed condition.
    rehearse: a dry run before the tag exists (compute-rehearse): L1's
    commit, tree and rustc stand in for the tag's; nothing else is relaxed."""
    controller, nodes = load_compute_pins(ctx)
    if controller is None:
        raise Refused("compute builds: no controller pinned (sudo k2sign-admin pin-compute-controller <fp> <the controller key>)")
    if not nodes:
        raise Refused("compute builds: no compute nodes pinned (sudo k2sign-admin pin-compute-node <name> <pem>)")
    if rehearse:
        t, t_tree, pin = rehearsal_target(bundle)
        base = None
    else:
        t, base, t_tree = release_commit(ctx, pol, version, session["base_commit"] if session else None)
        if not t_tree:
            raise Refused("GitHub did not say which tree v%s (%s) has" % (version, t[:12]))
        pin = rust_pin_at(ctx, pol, version, t)
    commit_obj = None
    if bundle.get("commit_object") is not None and not rehearse:
        try:
            raw = base64.b64decode(bundle["commit_object"], validate=True)
        except Exception:
            raise Refused("the bundle's commit_object is not base64")
        commit_obj = parse_commit_object(raw)
    label_arch = {lab: arch for arch, pair in COMPUTE_PAIRS.items() for lab in pair[:2]}
    # A CPU hint's name passes here; check_plan then wants it in the plan, as K2 sets it.
    env_ok = set(COMPUTE_PLAN_ENV) | set(COMPUTE_CPU_HINTS)
    now = ctx.now()
    if session is not None:
        not_before = int(session.get("opened", session["approved"])) - COMPUTE_SKEW_SECS
        since = "this version's first signing approval (%s)" % hhmm(not_before + COMPUTE_SKEW_SECS)
    else:
        not_before = now - int(pol["compute_receipt_max_hours"]) * 3600
        since = "the last %s hours" % pol["compute_receipt_max_hours"]
    oldest = now - int(pol["compute_receipt_max_hours"]) * 3600
    seen, out, brands = {}, {}, {}
    for label, body, sig, plan in compute_bundle_receipts(bundle):
        _, _, argv_key, needs_key, _ = COMPUTE_PAIRS[label_arch[label]]
        argv = pol[argv_key].split()
        want_argv = hashlib.sha256(canonical_json(argv).encode()).hexdigest()
        want_needs = [n.replace("{rust_pin}", pin) for n in pol[needs_key].split()]
        try:
            rc = json.loads(body)
        except ValueError:
            raise Refused("%s: the receipt body is not JSON" % label)
        if not isinstance(rc, dict):
            raise Refused("%s: the receipt body is not an object" % label)
        fp = str(rc.get("node_fp", ""))
        if fp not in nodes:
            raise Refused("%s: the receipt is from node %s…, which is not pinned (k2sign-admin pin-compute-node)"
                          % (label, fp[:16] or "?"))
        name, spki = nodes[fp]
        if not receipt_signature_ok(ctx, spki, body, sig, d):
            raise Refused("%s: the receipt's signature does not verify with node %s's pinned key" % (label, name))
        if rc.get("v") != 1:
            raise Refused("%s: receipt version %r, want 1" % (label, rc.get("v")))
        if rc.get("controller_fp") != controller:
            raise Refused("%s: the job was sent by controller %s…, not this Mac's pinned controller %s…"
                          % (label, str(rc.get("controller_fp"))[:16], controller[:16]))
        ex = rc.get("exit") or {}
        if rc.get("state") != "done" or not isinstance(ex, dict) or ex.get("code") != 0:
            raise Refused("%s: the job did not end done/exit 0 (%s, exit %s)" % (label, rc.get("state"), ex.get("code") if isinstance(ex, dict) else ex))
        if rc.get("argv_sha256") != want_argv:
            raise Refused("%s: the job did not run the release build command (%s)" % (label, " ".join(argv)))
        src = rc.get("src") or {}
        if not isinstance(src, dict) or not BASE_RE.match(str(src.get("commit", ""))) or not BASE_RE.match(str(src.get("tree", ""))):
            raise Refused("%s: the receipt names no source commit and tree" % label)
        if src.get("dirty_sha256"):
            raise Refused("%s: the job ran uncommitted changes (--dirty)" % label)
        if src["tree"] != t_tree:
            raise Refused("%s: the job built tree %s, but v%s's tree is %s" % (label, src["tree"][:12], version, t_tree[:12]))
        if src["commit"] != t:
            if commit_obj is None:
                raise Refused("%s: the job built commit %s, not v%s (%s), and the bundle has no commit object to bind it"
                              % (label, src["commit"][:12], version, t[:12]))
            c_sha, c_tree, c_parents = commit_obj
            if c_sha != src["commit"]:
                raise Refused("%s: the job built commit %s, not the bundle's commit %s" % (label, src["commit"][:12], c_sha[:12]))
            if c_tree != t_tree:
                raise Refused("%s: commit %s has tree %s, not v%s's %s" % (label, c_sha[:12], c_tree[:12], version, t_tree[:12]))
            if c_parents != [base]:
                raise Refused("%s: commit %s's parent is %s, not the approved base %s"
                              % (label, c_sha[:12], ",".join(p[:12] for p in c_parents) or "none", base[:12]))
        if src.get("warmth") != "private":
            raise Refused("%s: the job built in a shared target dir (warmth %r): a release build must be a secret job, "
                          "which uses only its own target, CARGO_HOME and sccache" % (label, src.get("warmth")))
        names = [str(n) for n in (rc.get("env_names") or [])]
        if JOB_CACHE_ENV in names:
            raise Refused("%s: the job ran with a --cache mount" % label)
        extra = sorted(n for n in set(names) if n not in env_ok and n not in COMPUTE_NODE_ENV and not n.startswith("K2_"))
        if extra:
            raise Refused("%s: the job ran with env the release build doesn't set: %s" % (label, ", ".join(extra[:5])))
        started, ended = rc.get("started_at"), rc.get("ended_at")
        if not isinstance(started, int) or not isinstance(ended, int) or ended < started:
            raise Refused("%s: the receipt has no start and end time" % label)
        if started < not_before or ended < oldest:
            raise Refused("%s: an old receipt: the job started %s, before %s" % (label, hhmm(started), since))
        if ended > now + COMPUTE_SKEW_SECS:
            raise Refused("%s: the receipt ends in the future (%s)" % (label, hhmm(ended)))
        rustc = (rc.get("tools_used") or {}).get("rustc")
        if rustc != pin:
            raise Refused("%s: the job's rustc was %s, the tag pins %s" % (label, rustc, pin))
        brands[label] = check_plan(label, plan, rc, pol, argv, want_needs)
        rid = hashlib.sha256(body.encode()).hexdigest()
        seen[label] = (rc, receipt_artifacts(label, rc), name)
        out[label] = {"job": rc.get("job_id"), "node": name, "node_fp": fp, "receipt": rid,
                      "ended": iso(ended), "tools_used": rc.get("tools_used") or {}}
    for label in ("L2", "V2"):
        if label in seen:
            out[label]["cross"] = check_cross_build_info(label, bundle, seen[label][1], pol)
    jobs = [rc.get("job_id") for rc, _, _ in seen.values()]
    if len(set(jobs)) != len(jobs):
        raise Refused("one job is offered as two builds (%s)" % ", ".join(sorted(seen)))
    arches = bundle_arches(bundle)
    for arch in arches:
        lab, vlab, _, _, dual_key = COMPUTE_PAIRS[arch]
        (l1, a1, n1), (v1, av, nv) = seen[lab], seen[vlab]
        if l1.get("node_fp") == v1.get("node_fp"):
            raise Refused("%s ran on the same node as %s (%s): the dual build needs a second node" % (vlab, lab, n1))
        if sorted(l1.get("secret_env") or []) != sorted(v1.get("secret_env") or []):
            raise Refused("%s got other vault secrets than %s: the two builds are not the same build" % (vlab, lab))
        for n in pol[dual_key].split():
            k = "dist/" + n
            if k not in a1:
                raise Refused("%s match: %s's receipt lists no %s" % (vlab, lab, n))
            if k not in av:
                raise Refused("%s match missing: %s's receipt lists no %s (the dual build must reproduce it)" % (vlab, vlab, n))
            if a1[k]["sha256"] != av[k]["sha256"] or a1[k]["bytes"] != av[k]["bytes"]:
                raise Refused("%s mismatch: %s differs between %s on %s (%s…) and %s on %s (%s…)"
                              % (vlab, n, lab, n1, a1[k]["sha256"][:12], vlab, nv, av[k]["sha256"][:12]))
    # One brand for every job (H2, 0.47.3), the tagged folder, and the one
    # the approved release is: a K5 release's Linux files are K5's.
    if len(set(brands.values())) != 1:
        raise Refused("the jobs build different brands (%s): one release, one brand"
                      % "; ".join("%s %s" % (k, v[0] if v else "brand k2") for k, v in sorted(brands.items())))
    brand = brands["L1"]
    if brand is not None and not rehearse:
        check_brand_tree(ctx, pol, version, t, brand[0], brand[1])
    brand_id = brand[0].rsplit("/", 1)[1] if brand else "k2"
    want_brand = session_brand(pol, session)
    if want_brand is not None and brand_id != want_brand:
        raise Refused("this release is %s (its approval names %s's Mac app), but the compute builds are brand %s "
                      "(%s): their Linux binaries would carry K5_BRAND_MARK=%s. Build them with "
                      "K2_BRAND_DIR=brand/%s (compute-release.sh sends BUILD_BRAND_DIR)"
                      % (want_brand.upper(), want_brand.upper(), brand_id,
                         "BUILD_BRAND_DIR=%s" % brand[0] if brand else "no BUILD_BRAND_DIR", brand_id, want_brand))
    l1 = seen["L1"][0]
    summary = {"tag_commit": t, "tree": t_tree, "base": base, "built_commit": l1["src"]["commit"], "rust": pin,
               "arches": arches, "jobs": out,
               "brand": {"id": brand_id, "dir": brand[0], "tree": brand[1]} if brand else None}
    if asset is not None:
        arch = LINUX_BUILT.get(asset)
        if arch not in arches:
            raise Refused("%s: the compute evidence has no %s build" % (asset, arch))
        lab = COMPUTE_PAIRS[arch][0]
        a1 = seen[lab][1]
        k = "dist/" + asset
        if k not in a1:
            raise Refused("%s is not an artifact in %s's signed receipt" % (asset, lab))
        sha = sha256_file(path)
        if a1[k]["sha256"] != sha or a1[k]["bytes"] != os.path.getsize(path):
            raise Refused("%s: these bytes (%s…) are not %s's signed artifact (%s…)" % (asset, sha[:12], lab, a1[k]["sha256"][:12]))
        # A plan that names a brand: the file carries that brand's mark (the
        # build checked it too; scripts/brand/check-brand-mark.py).
        if brand is not None:
            linux_brand_check(asset, path, brand_id, "its build was brand %s (%s)" % (brand_id, brand[0]))
    return summary


def compute_session(ctx, pol, version):
    """The approved, unexpired session (approval on), else None."""
    if pol["approval"] != "on":
        return None
    sess = load_session(ctx, version)
    if sess is None:
        raise Refused("no approved signing session for %s" % version)
    if ctx.now() > sess["expires"]:
        raise Refused("the signing session for %s expired at %s; re-approve (release.sh asks)" % (version, hhmm(sess["expires"])))
    return sess


def compute_covers(ctx, version, asset):
    """Registered compute evidence for this version that has a build of
    this asset's arch (x86_64 always; aarch64 only with L2 and V2)."""
    p = compute_state_path(ctx, version)
    if not os.path.exists(p):
        return False
    return LINUX_BUILT.get(asset) in bundle_arches(read_json(p).get("bundle"))


def compute_evidence(ctx, pol, asset, version, path, session, d):
    """A compute-built file: the registered bundle, checked again in full."""
    st = read_json(compute_state_path(ctx, version))
    compute_check(ctx, pol, version, session, st["bundle"], d, asset, path)
    linux_bytes_check(ctx, asset, version, path)


def verb_compute_evidence(ctx, args):
    """Register a release's K2 Compute evidence (L1 + V1 signed receipts and
    the built commit object, JSON on stdin) after checking all of it. From
    then on that version's compute assets sign only on this evidence.

    Registered evidence is never replaced: the same bundle again (byte for
    byte: a sign-daemon.sh re-run) is checked again and kept; any other
    bundle is refused until root clears the version
    (k2sign-admin clear-compute-evidence, audited)."""
    if len(args) != 1:
        raise Usage("compute-evidence <version>   (the evidence bundle on stdin)")
    version = check_version(args[0])
    check_pins(ctx)
    pol = load_policy(ctx)
    with Locked(ctx), Scratch(ctx) as d:
        state_dirs(ctx)
        sess = compute_session(ctx, pol, version)
        p = os.path.join(d, "bundle.json")
        if read_stdin_to(ctx, p, COMPUTE_BUNDLE_MAX) == 0:
            raise Refused("no compute evidence on stdin")
        bundle_sha = sha256_file(p)
        try:
            bundle = read_json(p)
        except ValueError:
            raise Refused("the compute evidence is not JSON")
        state_path = compute_state_path(ctx, version)
        again = False
        if os.path.exists(state_path):
            old = read_json(state_path)
            # Evidence registered before this rule has no bundle_sha256: the
            # parsed bundle must then be the same.
            if old.get("bundle_sha256"):
                again = old["bundle_sha256"] == bundle_sha
            else:
                again = old.get("bundle") == bundle
            if not again:
                msg = ("%s already has other compute evidence (registered %s, bundle sha256 %s…): registered evidence "
                       "is never replaced. To register new evidence, root clears it first: "
                       "sudo /usr/local/libexec/k2sign/k2sign-admin clear-compute-evidence %s"
                       % (version, hhmm(int(old.get("registered") or 0)), str(old.get("bundle_sha256") or "?")[:16], version))
                audit(ctx, version, "REFUSED-COMPUTE-EVIDENCE", detail=msg)
                raise Refused(msg)
        try:
            summary = compute_check(ctx, pol, version, sess, bundle, d)
            used_path = os.path.join(ctx.state, "compute", "receipts.tsv")
            used = {}
            if os.path.exists(used_path):
                for line in open(used_path).read().splitlines():
                    rid, v = line.split("\t")
                    used[rid] = v
            for label, j in sorted(summary["jobs"].items()):
                if used.get(j["receipt"], version) != version:
                    raise Refused("%s: a replayed receipt: it was registered for %s" % (label, used[j["receipt"]]))
        except Refused as e:
            audit(ctx, version, "REFUSED-COMPUTE-EVIDENCE", detail=str(e))
            raise
        new_lines = "".join("%s\t%s\n" % (j["receipt"], version) for j in summary["jobs"].values() if j["receipt"] not in used)
        if new_lines:
            append_text(ctx, used_path, new_lines)
        if not again:
            write_file(ctx, state_path, json.dumps({"bundle": bundle, "bundle_sha256": bundle_sha,
                                                    "registered": ctx.now(), "summary": summary}, sort_keys=True))
        jobs = "; ".join("%s job %s on %s receipt %s" % (k, v["job"], v["node"], v["receipt"][:16])
                         for k, v in sorted(summary["jobs"].items()))
        audit(ctx, version, "COMPUTE-EVIDENCE-AGAIN" if again else "COMPUTE-EVIDENCE",
              detail="bundle %s; tree %s; %s" % (bundle_sha[:16], summary["tree"], jobs))
    print(json.dumps({"ok": True, "version": version, "again": again, "summary": summary}, sort_keys=True))
    say("compute evidence for %s %s: %s, tree %s"
        % (version, "already registered (the same bundle, checked again)" if again else "registered",
           "; ".join("%s on %s" % (k, summary["jobs"][k]["node"]) for k in COMPUTE_LABELS if k in summary["jobs"]), summary["tree"][:12]))


def verb_compute_rehearse(ctx, args):
    """A dry run of compute-evidence before a release (the ceremony, and any
    time): L1's and V1's receipts from a shadow run (bundle on stdin) are
    checked against the REAL pins, every S3b rule but the tag (none yet:
    L1's own commit, tree and rustc stand in for it, and V1 must match
    them). Read-only: no session needed, nothing registered, nothing signed,
    no replay entry; one audit line."""
    if args:
        raise Usage("compute-rehearse   (an evidence bundle on stdin: compute_release.py evidence-bundle of a shadow run)")
    check_pins(ctx)
    pol = load_policy(ctx)
    with Locked(ctx), Scratch(ctx) as d:
        state_dirs(ctx)
        p = os.path.join(d, "bundle.json")
        if read_stdin_to(ctx, p, COMPUTE_BUNDLE_MAX) == 0:
            raise Refused("no compute evidence on stdin")
        bundle_sha = sha256_file(p)
        try:
            bundle = read_json(p)
        except ValueError:
            raise Refused("the compute evidence is not JSON")
        try:
            summary = compute_check(ctx, pol, "(rehearsal)", None, bundle, d, rehearse=True)
        except Refused as e:
            audit(ctx, "rehearsal", "REFUSED-COMPUTE-REHEARSAL", detail="bundle %s; %s" % (bundle_sha[:16], e))
            raise
        audit(ctx, "rehearsal", "COMPUTE-REHEARSAL", detail="bundle %s; tree %s; %s" % (bundle_sha[:16], summary["tree"], "; ".join(
            "%s job %s on %s" % (k, v["job"], v["node"]) for k, v in sorted(summary["jobs"].items()))))
    print(json.dumps({"ok": True, "rehearsal": True, "summary": summary}, sort_keys=True))
    say("rehearsal passed: %s verify with the pinned keys and controller, and every dual-built file "
        "matches (nothing was registered or signed)" % "; ".join("%s on %s" % (k, summary["jobs"][k]["node"]) for k in COMPUTE_LABELS if k in summary["jobs"]))


def verb_compute_pins(ctx, args):
    """What the signer trusts for compute builds (release.sh's pre-flight)."""
    if args:
        raise Usage("compute-pins")
    check_pins(ctx)
    pol = load_policy(ctx)
    controller, nodes = load_compute_pins(ctx)
    # aarch64_cross: what an aarch64 build must record to be signed from
    # compute (release.sh's pre-flight keeps aarch64 on GitHub without it).
    print(json.dumps({"controller": controller,
                      "nodes": sorted(({"name": n, "fp": fp} for fp, (n, _) in nodes.items()), key=lambda x: x["name"]),
                      "aarch64_cross": {"zig_tarball_sha256": pol["compute_aarch64_zig_sha256"],
                                        "cargo_zigbuild_crate_sha256": pol["compute_aarch64_zigbuild_sha256"]},
                      # The brand folders a compute build may name (release.sh's pre-flight).
                      "brand_dirs": pol["compute_brand_dirs"].split()},
                     sort_keys=True))


# ── web-bundle manifests (the relays' K5 web client, k2-connect PR #86) ───
#
# The relays serve a brand's web client from a manifest that lists every
# file by path, sha256 and size, and they trust it only with our update
# keys (U2 or U3, never U1): the signature, the global signature over the
# trusted comment, and that comment exactly "timestamp:<n>\tfile:<the
# manifest's file name>\tversion:<release>" (sign_and_check's U2 form). The
# asset is web-bundle-manifest-<brand>.json: named in the approval like
# every other file (the brand is in the name the person approves), but
# published as manifest.json, so the file: field says manifest.json
# (tc_file_name; the brand and release are inside the signed bytes, the
# release in version: too). These are the bytes the relay's own
# make-manifest printed; the signer checks them and signs them as they
# came in (never re-serialised). The rules are the relay's parse_manifest,
# so nothing is signed that a relay would refuse; and the serial only goes
# up per brand (state/web/<brand>.json): no rollback, no reuse.
#
# The only evidence is the content itself: there is no build attestation
# for a web bundle yet. What the approval adds: this release, this brand,
# once (one sha per asset per version, REFUSED-SWAP).

WEB_BRANDS = ("k2", "k5", "k5-preview")
WEB_MANIFEST_RE = re.compile(r"^web-bundle-manifest-(k2|k5|k5-preview)\.json$")
WEB_MANIFEST_PREFIX = "web-bundle-manifest-"
# The name the relays fetch a manifest under (their K2BS_MANIFEST_URL's
# basename), so the trusted comment's file: field.
WEB_PUBLISHED_NAME = "manifest.json"
WEB_SCHEMA = "k2-web-bundle/1"
WEB_KEYS = {"schema", "brand", "serial", "release", "files"}
WEB_FILE_KEYS = {"path", "sha256", "size"}
# The relay's defaults (k2-app-edge-bundle-sync: MAX_MANIFEST_BYTES,
# K2BS_MAX_FILES, K2BS_MAX_FILE_BYTES, K2BS_MAX_TOTAL_BYTES, the serial range).
WEB_MANIFEST_MAX = 4 << 20
WEB_MAX_FILES = 20000
WEB_MAX_FILE_BYTES = 64 << 20
WEB_MAX_TOTAL_BYTES = 1 << 30
WEB_SERIAL_MAX = 10 ** 12
# app-edge's segment_ok: no empty segment (so no leading "/" or "//"), and
# none that starts with "." (so no "." or "..", nothing hidden).
WEB_SEGMENT_RE = re.compile(r"^[A-Za-z0-9_~@+=,-][A-Za-z0-9._~@+=,-]{0,254}$")
WEB_VERDIR_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._+-]{0,63}$")


def web_manifest_brand(asset):
    """The brand of a web-bundle manifest asset name, else None."""
    m = WEB_MANIFEST_RE.match(asset or "")
    return m.group(1) if m else None


def web_serial_path(ctx, brand):
    return os.path.join(ctx.state, "web", brand + ".json")


def web_last(ctx, brand):
    """The last manifest signed for a brand ({serial, release, sha256, ...}) or None."""
    path = web_serial_path(ctx, brand)
    raw = read_var(ctx, path)
    if raw is None:
        return None
    try:
        rec = json.loads(raw.decode())
    except ValueError:
        raise Refused("state/web/%s.json is corrupt" % brand)
    s = rec.get("serial") if isinstance(rec, dict) else None
    if (not isinstance(s, int) or isinstance(s, bool) or not 1 <= s <= WEB_SERIAL_MAX
            or rec.get("brand") != brand or not HEX64_RE.match(str(rec.get("sha256", "")))):
        raise Refused("state/web/%s.json is corrupt" % brand)
    return rec


def web_json(raw, asset):
    """Strict JSON: UTF-8, no repeated key, no NaN/Infinity, no floats."""
    def pairs(kv):
        d = {}
        for k, v in kv:
            if k in d:
                raise Refused("%s: key %r appears twice" % (asset, k))
            d[k] = v
        return d

    def nope(x):
        raise Refused("%s: %s is not allowed" % (asset, x))
    try:
        text = raw.decode("utf-8")
    except UnicodeDecodeError:
        raise Refused("%s: not UTF-8" % asset)
    try:
        return json.loads(text, object_pairs_hook=pairs, parse_constant=nope, parse_float=nope)
    except Refused:
        raise
    except ValueError as e:
        raise Refused("%s: not JSON (%s)" % (asset, first_line(str(e), 120)))


def web_manifest_evidence(ctx, asset, version, path, sha):
    """The checks a web-bundle manifest must pass before it is signed.
    Returns (brand, serial, number of files)."""
    brand = web_manifest_brand(asset)
    if brand is None:
        raise Refused("%s: not a web-bundle manifest name" % asset)
    if os.path.getsize(path) > WEB_MANIFEST_MAX:
        raise Refused("%s: over %d bytes" % (asset, WEB_MANIFEST_MAX))
    with open(path, "rb") as f:
        m = web_json(f.read(), asset)
    if not isinstance(m, dict):
        raise Refused("%s: not a JSON object" % asset)
    if set(m) != WEB_KEYS:
        raise Refused("%s: the keys must be exactly %s (got %s)" % (asset, ", ".join(sorted(WEB_KEYS)),
                                                                     ", ".join(sorted(m))[:200]))
    if m["schema"] != WEB_SCHEMA:
        raise Refused("%s: schema must be %s" % (asset, WEB_SCHEMA))
    if m["brand"] not in WEB_BRANDS:
        raise Refused("%s: brand %r is not one we build (%s)" % (asset, m["brand"], ", ".join(WEB_BRANDS)))
    if m["brand"] != brand:
        raise Refused("%s: brand is %r, the file name says %s" % (asset, m["brand"], brand))
    if m["release"] != version:
        raise Refused("%s: release is %r, the session is %s" % (asset, m["release"], version))
    serial = m["serial"]
    if not isinstance(serial, int) or isinstance(serial, bool) or not 1 <= serial <= WEB_SERIAL_MAX:
        raise Refused("%s: serial must be an integer from 1 to %d" % (asset, WEB_SERIAL_MAX))
    files = m["files"]
    if not isinstance(files, list) or not files:
        raise Refused("%s: files must be a non-empty list" % asset)
    if len(files) > WEB_MAX_FILES:
        raise Refused("%s: more than %d files" % (asset, WEB_MAX_FILES))
    seen, total = set(), 0
    for e in files:
        if not isinstance(e, dict) or set(e) != WEB_FILE_KEYS:
            raise Refused("%s: each file must have exactly path, sha256 and size" % asset)
        p, h, n = e["path"], e["sha256"], e["size"]
        if not isinstance(p, str):
            raise Refused("%s: a path is not a string" % asset)
        segs = p.split("/")
        if not all(WEB_SEGMENT_RE.match(s) for s in segs):
            raise Refused("%s: unsafe path %r (relative, no empty, '.' or '..' segment, none starting with '.')"
                          % (asset, p[:200]))
        if segs[0] == "loader":
            if len(segs) != 2:
                raise Refused("%s: loader files must be loader/<name>: %r" % (asset, p[:200]))
        elif segs[0] == "app":
            if len(segs) < 3 or not WEB_VERDIR_RE.match(segs[1]):
                raise Refused("%s: app files must be app/<version>/...: %r" % (asset, p[:200]))
        else:
            raise Refused("%s: a path must start with loader/ or app/: %r" % (asset, p[:200]))
        if p in seen:
            raise Refused("%s: path %r is listed twice" % (asset, p[:200]))
        seen.add(p)
        if not isinstance(h, str) or not HEX64_RE.match(h):
            raise Refused("%s: the sha256 of %r is not 64 lowercase hex" % (asset, p[:200]))
        if not isinstance(n, int) or isinstance(n, bool) or not 0 <= n <= WEB_MAX_FILE_BYTES:
            raise Refused("%s: the size of %r must be an integer from 0 to %d" % (asset, p[:200], WEB_MAX_FILE_BYTES))
        total += n
    if total > WEB_MAX_TOTAL_BYTES:
        raise Refused("%s: the files add up to more than %d bytes" % (asset, WEB_MAX_TOTAL_BYTES))
    for p in seen:
        parts = p.split("/")
        for i in range(1, len(parts)):
            if "/".join(parts[:i]) in seen:
                raise Refused("%s: %r is both a file and a folder" % (asset, "/".join(parts[:i])))
    if "loader/index.html" not in seen:
        raise Refused("%s: no loader/index.html" % asset)
    last = web_last(ctx, brand)
    if last is not None and serial <= last["serial"]:
        # The same bytes again (a resumed run) re-sign; anything else at or
        # below the last serial would be a rollback or a reused serial.
        if not (serial == last["serial"] and sha == last["sha256"]):
            raise Refused("%s: serial %d is not above %d, the last one signed for %s (release %s): "
                          "a web bundle never rolls back or reuses a serial"
                          % (asset, serial, last["serial"], brand, last.get("release")))
    return brand, serial, len(files)


def web_record(ctx, brand, serial, version, asset, sha):
    """After signing: the brand's last serial (the next must be above it)."""
    write_file(ctx, web_serial_path(ctx, brand), json.dumps(
        {"brand": brand, "serial": serial, "release": version, "asset": asset, "sha256": sha,
         "signed": iso(ctx.now())}, sort_keys=True))


def check_evidence(ctx, pol, slot, asset, version, path, session, d):
    """Every real file needs its own evidence; an approval alone never signs.
    Returns (brand, serial, files) for a web-bundle manifest, else None."""
    if web_manifest_brand(asset) is not None:
        # Content checks only (no outside evidence to stand in for), so the
        # test mode's K2SIGN_TEST_EVIDENCE=accept never skips them.
        if slot != "u2":
            raise Refused("%s: a web-bundle manifest is signed with U2 only, never %s" % (asset, slot.upper()))
        return web_manifest_evidence(ctx, asset, version, path, sha256_file(path))
    if ctx.test_evidence_accept():
        # The brand rule is a content check: the test mode never skips it.
        version_brand_check(asset, version, path)
        return None
    if asset in pol["compute_assets"].split() and compute_covers(ctx, version, asset):
        # Registered compute evidence with a build of this arch decides
        # this asset: no fallback.
        compute_evidence(ctx, pol, asset, version, path, session, d)
    elif asset in LINUX_BUILT:
        linux_evidence(ctx, pol, asset, version, path, session, d)
    elif asset in mac_apps(pol):
        app_evidence(ctx, pol, version, path, d, mac_apps(pol)[asset])
    elif dmg_asset_app(pol, asset, version) is not None:
        if slot != "u2":
            raise Refused("%s: a disk image is signed with U2 only (the successor note's download), never %s"
                          % (asset, slot.upper()))
        dmg_evidence(ctx, pol, asset, version, path, d, dmg_asset_app(pol, asset, version))
    elif asset in MAC_DAEMONS:
        mac_daemon_evidence(ctx, pol, version, path, d, session, asset)
    elif asset in windows_assets(pol, version):
        pe_evidence(asset, path)
    elif asset == SUCCESSOR_ASSET:
        successor_evidence(ctx, pol, slot, path)
    else:
        raise Refused("%s: no evidence rule for this asset" % asset)
    # Whatever the session names (a Linux-only one too): 0.47.0+ is K5's.
    version_brand_check(asset, version, path)



# ── verbs ──────────────────────────────────────────────────────────────────

def read_stdin_to(ctx, path, limit):
    n = 0
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(fd, "wb") as out:
        src = sys.stdin.buffer
        while True:
            chunk = src.read(1 << 20)
            if not chunk:
                break
            n += len(chunk)
            if n > limit:
                raise Refused("input is larger than the policy's max_stdin_mb")
            out.write(chunk)
    return n


class Scratch:
    def __init__(self, ctx):
        self.ctx = ctx

    def __enter__(self):
        if self.ctx.admin:
            if self.ctx.test:
                # Test mode only: the wrapper drops TMPDIR, so the scratch
                # goes in a fresh 0700 folder under the test root, never
                # the host's /tmp. No fallback: if it can't be made, stop.
                self.base = os.path.join(self.ctx.test_root, "admin-tmp-" + secrets.token_hex(8))
                try:
                    os.mkdir(self.base, 0o700)
                except OSError as e:
                    raise Refused("test mode: cannot make the admin scratch folder %s (%s)" % (self.base, e))
                try:
                    self.dir = tempfile.mkdtemp(prefix="k2sign-admin-", dir=self.base)
                except BaseException:
                    shutil.rmtree(self.base, ignore_errors=True)
                    raise
                return self.dir
            # Root's scratch never sits in a folder the signing user owns (N1).
            self.dir = tempfile.mkdtemp(prefix="k2sign-admin-")
            os.chmod(self.dir, 0o700)
            return self.dir
        mkdirs(self.ctx, self.ctx.tmp)
        self.dir = os.path.join(self.ctx.tmp, secrets.token_hex(8))
        os.mkdir(self.dir, 0o700)
        return self.dir

    def __exit__(self, *a):
        shutil.rmtree(self.dir, ignore_errors=True)
        if self.ctx.admin and self.ctx.test:
            # Test mode only: the fresh folder __enter__ made.
            shutil.rmtree(self.base, ignore_errors=True)


def verb_preflight(ctx, args):
    windows = "--windows" in args
    args = [a for a in args if a != "--windows"]
    if len(args) != 1:
        raise Usage("preflight <version> [--windows]")
    version = check_version(args[0])
    check_pins(ctx)
    pol = load_policy(ctx)
    check_var(ctx)
    mv = minisign_version(ctx)
    keys = load_pubkeys(ctx)
    pinned_pubkey(ctx, "u1")
    pinned_pubkey(ctx, "u2")
    if pol["approval"] == "on" and not os.path.isfile(os.path.join(ctx.etc, "approver.pem")):
        raise Refused("no approver key enrolled (open K2 Release Approve → Enrol, then k2sign-admin set-approver)")
    gh_v = gh_version(ctx)
    # The GitHub token reads the repository (the S3 evidence for Linux files).
    gh_api(ctx, pol, "/repos/%s" % pol["repo"])
    ids = {}
    with Locked(ctx), Scratch(ctx) as d:
        p = os.path.join(d, SELF_TEST_ASSET)
        write_file(ctx, p, "K2 updater signing preflight %s\n" % version)
        for slot in ("u1", "u2"):
            text, key_id, tc = sign_and_check(ctx, slot, p, SELF_TEST_ASSET, version)
            ids[slot] = key_id
            audit(ctx, version, "SIGNED", slot, SELF_TEST_ASSET, sha256_file(p), key_id, tc, "preflight")
    out = {"ok": True, "version": version, "minisign": mv, "approval": pol["approval"],
           "u1": ids["u1"], "u2": ids["u2"], "u3": b64_key_id(keys["u3"]) if "u3" in keys else None, "gh": gh_v}
    if windows and ac_on(pol):
        out["ac"] = ac_selfcheck(ctx, pol)
    print(json.dumps(out, sort_keys=True))
    say("preflight ok: U1 %s and U2 %s sign and verify with the pinned keys; approval %s"
        % (ids["u1"], ids["u2"], pol["approval"]))


def parse_approval_args(args, what):
    windows = reapprove = replace = False
    rest = []
    for a in args:
        if a == "--windows":
            windows = True
        elif a == "--reapprove":
            reapprove = True
        elif a == "--replace":
            replace = True
        elif a.startswith("--"):
            raise Usage("%s: unknown flag %s" % (what, a))
        else:
            rest.append(a)
    if len(rest) < 3:
        raise Usage("%s <version> <base-commit> <asset>... [--windows] [--reapprove | --replace]" % what)
    version = check_version(rest[0])
    base = rest[1]
    if not BASE_RE.match(base):
        raise Usage("base commit must be 40 lowercase hex (git rev-parse HEAD)")
    assets = []
    for a in rest[2:]:
        check_asset_name(a)
        if a in assets:
            raise Usage("asset %s listed twice" % a)
        assets.append(a)
    if reapprove and replace:
        raise Usage("%s: --reapprove and --replace don't go together" % what)
    return version, base, sorted(assets), windows, reapprove, replace


def check_asset_list(pol, version, assets, windows):
    """The rules an approval's asset list must pass (check_new_session), and
    the stand-in session of a rehearsal's `check` with it."""
    win = windows_assets(pol, version)
    signable = allowed_assets(pol, "u1", version) | allowed_assets(pol, "u2", version)
    for a in assets:
        if a == SELF_TEST_ASSET:
            raise Refused("%s is signed by preflight only; don't list it" % a)
        if a not in signable:
            raise Refused("asset %s is not signable" % a)
        if a in win and not windows:
            raise Refused("Windows setup not approved for %s (pass --windows to include it)" % version)
    if windows and not any(a in win for a in assets):
        raise Refused("--windows without a Windows setup in the asset list")
    # One release is one Mac app: its update bundles (the Apple silicon one
    # and the Intel Mac's, mac_apps_x64) and its disk images count as it.
    apps = [a for a in assets if a in mac_apps(pol)]
    names = sorted({mac_apps(pol)[a]["name"] for a in apps}
                   | {dmg_asset_app(pol, a, version)["name"] for a in assets if dmg_asset_app(pol, a, version)})
    if len(names) > 1:
        raise Refused("one release is one Mac app: the asset list has %s" % " and ".join(names))
    # The Intel Mac's daemon only beside an app with an Intel build (its
    # k2-ptyd is checked against that app's id).
    if MAC_DAEMON_X64 in assets and not any(mac_apps(pol)[a]["arch"] == "x86_64" for a in apps):
        raise Refused("%s needs the approval to list the Intel update bundle (<name>_x64.app.tar.gz) of an app with "
                      "an Intel build (mac_apps_x64: %s)" % (MAC_DAEMON_X64, pol["mac_apps_x64"] or "none"))
    if SUCCESSOR_ASSET in assets and not is_note_approval(assets):
        raise Refused("%s is approved alone, by its sha256 in the base field (a note approval), never in a "
                      "release's asset list" % SUCCESSOR_ASSET)


def check_new_session(ctx, pol, version, base, assets, windows, reapprove, replace=False):
    """The rules a new approval must pass (challenge, approve, admin approve).
    replace: a Touch ID approval that takes the place of this version's
    earlier one, which signed nothing (a run that stopped at a gate, then a
    fix commit). The earlier session may be gone (moved aside by hand) as
    long as state/last_version is this version."""
    check_asset_list(pol, version, assets, windows)
    if SUCCESSOR_ASSET in assets:
        if windows or reapprove or replace:
            raise Refused("a note approval takes no --windows, --reapprove or --replace: each note is its own approval")
        if is_rc(version):
            raise Refused("%s is a release candidate (a test release): it carries no successor note" % version)
        last = last_version(ctx)
        if last is None or vtuple(version) > vtuple(last):
            raise Refused("a note is approved for a released version (last_version %s, not %s)" % (last, version))
        # On a maintenance line, released means approved on that line too
        # (last_version, the newest line's, says nothing about it). A closed
        # line's released versions still take notes.
        st = line_state(ctx, version)
        if st["maintenance"] is not None and (st["last"] is None or vtuple(version) > vtuple(st["last"])):
            raise Refused("a note is approved for a released version (release line %s's last version %s, not %s)"
                          % (st["line"], st["last"], version))
        return
    existing = load_session(ctx, version)
    # Release lines: on a maintenance line, `last` is the line's last version
    # (not state/last_version, the newest line's); elsewhere it is
    # last_version, as before.
    st = line_state(ctx, version)
    last = st["last"]
    on_line = " (the last version on release line %s)" % st["line"] if st["maintenance"] is not None else ""
    if replace:
        line_refusal(st, version, "a replacement approval")
        if existing is None and last != version:
            raise Refused("%s has no earlier approval to replace (last_version %s%s)" % (version, last, on_line))
        if last is not None and vtuple(version) < vtuple(last):
            raise Refused("%s is older than %s%s: its approval is never replaced" % (version, last, on_line))
        if (existing is not None and existing["base_commit"] == base and sorted(existing["assets"]) == assets
                and bool(existing["windows"]) == windows):
            raise Refused("%s's session already has this base commit and asset list: nothing to replace" % version)
        used = unused_problems(ctx, version, existing)
        if used:
            raise Refused("%s's earlier approval was used (%s): it is never replaced; investigate (the release "
                          "may be out) and release a new version" % (version, "; ".join(used[:6])))
        return
    if existing is not None:
        if st["maintenance"] is not None:
            line_refusal(st, version, "a re-approval")
        if not reapprove:
            raise Refused("%s already has an approved session (approved %s, base %s); re-approving needs --reapprove "
                          "(or --replace for a new base when it signed nothing)"
                          % (version, hhmm(existing["approved"]), existing["base_commit"][:12]))
        if existing["base_commit"] != base:
            raise Refused("base commit differs from %s's approved session (%s, now %s)"
                          % (version, existing["base_commit"][:12], base[:12]))
    elif reapprove:
        raise Refused("no earlier session for %s to re-approve" % version)
    if existing is None:
        line_refusal(st, version)
    if existing is None and last is not None and vtuple(version) <= vtuple(last):
        raise Refused("%s is not newer than %s%s" % (version, last, on_line))


# ── signed approvals: K2-SIGNED-APPROVAL-1 (prd-signed-approvals-v1 S1) ──
#
# The wire format of crates/k2-approve (the Rust relying party) and the
# phone app. crates/k2-approve/fixtures/sa1 holds the shared fixtures, and
# tests/release/k2sign-sa1.sh checks this reader reaches the same verdict
# on every one. k2sign is the relying party: `challenge --format sa1` writes
# the payload once and keeps it; `approve <nonce> --record` checks a record
# against the keys pinned in etc/approvers/ and the bytes it kept. An
# approval's check and view are the pinned key's, never the record's (SA-5).

SA1_PREFIX = b"K2-SIGNED-APPROVAL-1\x00"
SA1_MAX = 16384
SA1_RECORD_MAX = 32768
SA1_MAX_INT = 9007199254740991
SA1_ISSUED_SKEW = 300
SA1_FIELDS = ("kind", "kind_v", "rp", "approver", "approver_keys", "nonce", "issued", "answer_by", "body")
SA1_RELEASE_FIELDS = ("version", "base_commit", "assets", "slots", "windows", "reapproval", "replacement",
                      "replaces_base", "max_signatures", "session_until")
# k2.release v2: v1's fields and what Windows code signing allows (slot "ac"): the
# publisher, how many programs, how often each, and which have no independent check.
# A release without the ac slot is still v1, so a phone that reads only v1 approves it.
SA1_RELEASE_AC_FIELDS = ("ac_subject", "ac_files", "ac_max_per_role", "ac_unchecked")
# A release candidate (x.y.z-rc.N) is its own kind, never k2.release: k2.release's
# version stays x.y.z, the shape every phone and daemon already checks, and a
# reader with no wording for k2.release-rc shows every field (its rule for an
# unknown kind), so the person reads the version and test_release before Face ID.
# The body is k2.release's plus test_release, which must be RC_LABEL.
SA1_RC_KIND = "k2.release-rc"
SA1_RC_FIELDS = ("test_release",)
SA1_RECORD_FIELDS = ("v", "payload_b64", "key_id", "alg", "sig_b64")
SA1_KIND_RE = re.compile(r"^[a-z0-9]+(\.[a-z0-9-]+)+$")
SA1_BODY_KEY_RE = re.compile(r"^[a-z][a-z0-9_]{0,63}$")
SA1_UTC_RE = re.compile(r"^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z$")
SA1_INT_RE = re.compile(r"^-?(0|[1-9][0-9]*)$")
HEX64_RE = re.compile(r"^[0-9a-f]{64}$")
HEX40_RE = re.compile(r"^[0-9a-f]{40}$")
SLOT_RE = re.compile(r"^[a-z0-9]{1,8}$")
APPROVER_NAME_RE = re.compile(r"^[a-z0-9][a-z0-9._-]{0,62}$")
APPROVERS = "approvers"  # etc/approvers/approvers.tsv + <name>.pem (the same layout as `k2 approve verify --keys`)
CHECKS = ("credential", "biometric")  # weakest first
VIEWS = ("page", "host", "device")  # weakest first
# The Mac's K2 Release Approve key (etc/approver.pem): Touch ID OR the login
# password, from a helper any same-user program can run (SA-19).
LEGACY_NAME, LEGACY_CHECK, LEGACY_VIEW = "mac-legacy", "credential", "host"
# The fingerprint words (crates/k2-approve/fixtures/sa1/wordlist.txt; a test keeps them equal).
WORDS = """
    acid acorn actor adult agent alarm album alley amber angle ankle apple apron arena armor arrow
    atlas attic award bacon badge bagel baker banjo barn basil basin beach beard bench berry bison
    blade blank bloom board boat bonus boots brain brick bride broom brush bucket buddy cabin cable
    cactus camel candy canoe canvas cargo carrot castle cedar chalk chart cheek chess chief cider
    cinema circle citrus clamp cliff clock cloud clover coast cobra cocoa comet coral cotton couch
    crane crayon creek crown cube daisy dancer delta denim desert diary dime dinner diver dock
    dollar donkey dragon drum duck eagle easel echo elbow elder ember engine equator fabric falcon
    farmer feast fence ferry fiddle finch flag flute forest fossil fox frost galaxy garden garlic
    gecko giant ginger glacier globe goat gravel guitar hammer harbor hazel helmet hiker honey
    hornet igloo island ivory jacket jaguar jelly jewel jockey judge jungle kayak kettle kiosk
    kitten koala ladder lagoon lantern laser lemon lentil lilac lion lizard lobster locket lotus
    magnet mango maple marble meadow melon meteor mirror mitten monkey mosaic motor muffin napkin
    nectar needle nickel noodle nutmeg oasis ocean olive onion orbit orchid otter oyster paddle
    panda parrot peach pebble pepper piano pickle pilot pirate planet plum pocket poet potato prism
    pumpkin puzzle quartz quilt rabbit radar raven ribbon rocket saddle salmon sandal scarf shovel
    silver skate sparrow spider sponge statue summit sunset tablet tango teapot tiger toast tomato
    tractor trumpet tulip tunnel turtle umbrella unicorn valley velvet violin volcano wagon walnut
    walrus whale willow window wizard yogurt zebra
""".split()


class Sa1Refused(Refused):
    """A signed-approval refusal with the contract's code."""

    def __init__(self, code, detail):
        Refused.__init__(self, "%s: %s" % (code, detail))
        self.code = code


def sa1_forbidden(cp):
    return (cp <= 0x1F or 0x7F <= cp <= 0x9F
            or cp in (0xAD, 0x34F, 0x61C, 0x115F, 0x1160, 0x17B4, 0x17B5, 0x3164, 0xFEFF, 0xFFA0)
            or 0x180B <= cp <= 0x180F or 0x200B <= cp <= 0x200F or 0x2028 <= cp <= 0x202E
            or 0x2060 <= cp <= 0x206F or 0xD800 <= cp <= 0xDFFF or 0xFDD0 <= cp <= 0xFDEF
            or 0xFE00 <= cp <= 0xFE0F or 0xFFF0 <= cp <= 0xFFFB or 0x1BCA0 <= cp <= 0x1BCA3
            or 0x1D173 <= cp <= 0x1D17A or 0xE0000 <= cp <= 0xE0FFF or (cp & 0xFFFE) == 0xFFFE)


def sa1_check_text(s):
    for ch in s:
        if sa1_forbidden(ord(ch)):
            raise Sa1Refused("forbidden_char", "a string holds U+%04X, which is not allowed in a signed approval" % ord(ch))


class Sa1Obj(list):
    """A JSON object from the strict reader: its (key, value) pairs, in order."""


def sa1_json(text):
    """The strict JSON form: the contract's codes for repeated keys, forbidden
    characters and non-whole numbers. Objects come back as Sa1Obj."""
    def pairs(items):
        seen = set()
        for k, _ in items:
            sa1_check_text(k)
            if k in seen:
                raise Sa1Refused("duplicate_key", "the key %r appears twice in one object" % k)
            seen.add(k)
        return Sa1Obj(items)

    def num(tok):
        raise Sa1Refused("not_integer", "%s is not a whole number (money is a string: \"125.00 USD\")" % tok)

    def whole(tok):
        if not SA1_INT_RE.match(tok) or tok == "-0":
            raise Sa1Refused("not_integer", "%s is not allowed (write whole numbers; 0, not -0)" % tok)
        n = int(tok)
        if not -SA1_MAX_INT <= n <= SA1_MAX_INT:
            raise Sa1Refused("not_integer", "%s is outside +-(2^53 - 1)" % tok)
        return n

    def const(tok):
        raise Sa1Refused("json", "%s is not JSON" % tok)

    try:
        v = json.loads(text, object_pairs_hook=pairs, parse_float=num, parse_int=whole, parse_constant=const,
                       strict=False)
    except Sa1Refused:
        raise
    except (ValueError, RecursionError) as e:
        raise Sa1Refused("json", "not JSON (%s)" % e)

    def walk(x, depth):
        if depth >= 8:
            raise Sa1Refused("json", "nested too deep")
        if isinstance(x, str):
            sa1_check_text(x)
        elif isinstance(x, Sa1Obj):
            for _, it in x:
                walk(it, depth + 1)
        elif isinstance(x, list):
            for it in x:
                walk(it, depth + 1)
    walk(v, 0)
    return v


def sa1_type(v):
    if v is None:
        return "null"
    if isinstance(v, bool):
        return "true/false"
    if isinstance(v, int):
        return "a whole number"
    if isinstance(v, str):
        return "a string"
    return "an object" if isinstance(v, Sa1Obj) else "a list"


def sa1_utc(s):
    if not SA1_UTC_RE.match(s):
        return None
    try:
        t = time.strptime(s, "%Y-%m-%dT%H:%M:%SZ")
    except ValueError:
        return None
    if not 2000 <= t.tm_year <= 9999 or t.tm_sec > 59:
        return None
    return calendar.timegm(t)


def sa1_parse_payload(b):
    """Every rule of the contract (contract-signed-approvals-wire-v1 §2-4), in
    its order. Returns a dict of the fields with body as a list of pairs."""
    if len(b) > SA1_MAX:
        raise Sa1Refused("too_large", "%d bytes; a payload is at most %d" % (len(b), SA1_MAX))
    if not b.startswith(SA1_PREFIX):
        raise Sa1Refused("prefix", "the bytes do not start with K2-SIGNED-APPROVAL-1 and a zero byte")
    try:
        text = b[len(SA1_PREFIX):].decode("utf-8")
    except UnicodeDecodeError as e:
        raise Sa1Refused("utf8", "not UTF-8 (%s)" % e.reason)
    v = sa1_json(text)
    if not isinstance(v, Sa1Obj):
        raise Sa1Refused("not_object", "the JSON is not one object")
    top = dict(v)
    for k, _ in v:
        if k not in SA1_FIELDS:
            raise Sa1Refused("unknown_field", "unknown field %r" % k)
    for f in SA1_FIELDS:
        if f not in top:
            raise Sa1Refused("missing_field", "missing field %s" % f)

    def want_str(f):
        x = top[f]
        if not isinstance(x, str):
            raise Sa1Refused("field_type", "%s must be a string, not %s" % (f, sa1_type(x)))
        return x

    def want_name(f):
        s = want_str(f)
        if not 1 <= len(s.encode("utf-8")) <= 128:
            raise Sa1Refused("field_format", "%s must be 1 to 128 bytes" % f)
        return s

    def want_time(f):
        s = want_str(f)
        t = sa1_utc(s)
        if t is None:
            raise Sa1Refused("field_format", "%s must be a UTC time like 2026-11-11T14:00:00Z, not %r" % (f, s))
        return s, t

    p = {}
    p["kind"] = want_str("kind")
    if len(p["kind"]) > 64 or not SA1_KIND_RE.match(p["kind"]):
        raise Sa1Refused("field_format", "kind %r must look like k2.release or com.example.refund" % p["kind"])
    kv = top["kind_v"]
    if isinstance(kv, bool) or not isinstance(kv, int):
        raise Sa1Refused("field_type", "kind_v must be a whole number, not %s" % sa1_type(kv))
    if not 1 <= kv <= 65535:
        raise Sa1Refused("field_format", "kind_v must be 1 to 65535")
    p["kind_v"] = kv
    p["rp"] = want_name("rp")
    p["approver"] = want_name("approver")
    ak = top["approver_keys"]
    if not isinstance(ak, list) or isinstance(ak, Sa1Obj):
        raise Sa1Refused("field_type", "approver_keys must be a list, not %s" % sa1_type(ak))
    keys = []
    for it in ak:
        if not isinstance(it, str):
            raise Sa1Refused("field_type", "approver_keys holds %s, not a key id" % sa1_type(it))
        if not HEX64_RE.match(it):
            raise Sa1Refused("field_format", "approver_keys: %r is not a key id (64 lowercase hex)" % it)
        if it in keys:
            raise Sa1Refused("field_format", "approver_keys lists %s twice" % it)
        keys.append(it)
    if not 1 <= len(keys) <= 16:
        raise Sa1Refused("field_format", "approver_keys must list 1 to 16 keys")
    p["approver_keys"] = keys
    p["nonce"] = want_str("nonce")
    if not NONCE_RE.match(p["nonce"]):
        raise Sa1Refused("field_format", "nonce must be 32 lowercase hex")
    p["issued"], p["issued_at"] = want_time("issued")
    p["answer_by"], p["answer_by_at"] = want_time("answer_by")
    body = top["body"]
    if not isinstance(body, Sa1Obj):
        raise Sa1Refused("field_type", "body must be an object, not %s" % sa1_type(body))
    if len(body) > 64:
        raise Sa1Refused("field_format", "body has more than 64 fields")
    out = []
    for k, x in body:
        if not SA1_BODY_KEY_RE.match(k):
            raise Sa1Refused("field_format", "body field name %r must be lowercase letters, digits and _ (starting with a letter)" % k)
        if isinstance(x, str) or isinstance(x, bool) or isinstance(x, int):
            out.append((k, x))
        elif isinstance(x, list) and not isinstance(x, Sa1Obj):
            for it in x:
                if not isinstance(it, str):
                    raise Sa1Refused("body_value", "body.%s lists %s; a body list holds strings only" % (k, sa1_type(it)))
            if len(x) > 256:
                raise Sa1Refused("field_format", "body.%s lists more than 256 items" % k)
            out.append((k, list(x)))
        else:
            raise Sa1Refused("body_value", "body.%s is %s; body is flat" % (k, sa1_type(x)))
    p["body"] = out
    if p["answer_by_at"] <= p["issued_at"]:
        raise Sa1Refused("times", "answer_by must be after issued")
    if p["kind"] in ("k2.release", SA1_RC_KIND):
        sa1_check_release(p)
    if p["kind"] == "k2.agent.access":
        sa1_check_agent_access(p)
    return p


# k2.agent.access v1 (agent-access-signed-on-v1, the K2 daemon is its relying
# party): the same strict shape as crates/k2-approve's payload.rs, so every
# reader refuses the same fixtures. k2sign never acts on this kind.
SA1_ACCESS_FIELDS = ("server_id", "server_name", "workspace", "agent", "toggle", "core", "label", "value")
SA1_TOGGLE_RE = re.compile(r"\A[a-z][a-z_]{0,39}\Z")
SA1_SERVER_ID_RE = re.compile(r"\A[0-9a-f]{16,64}\Z")


def sa1_check_agent_access(p):
    def shape(d):
        raise Sa1Refused("shape", "k2.agent.access: %s" % d)
    if p["kind_v"] != 1:
        shape("version %d is not one this reader knows (1)" % p["kind_v"])
    b = dict(p["body"])
    for k, _ in p["body"]:
        if k not in SA1_ACCESS_FIELDS:
            shape("unexpected body field %s" % k)
    for f in ("server_id", "server_name", "workspace", "agent", "toggle", "label"):
        if f not in b:
            shape("body field %s is missing" % f)
        if not isinstance(b[f], str):
            shape("%s must be a string" % f)
        if not 1 <= len(b[f]) <= 200:
            shape("%s must be 1 to 200 characters" % f)
    if not SA1_SERVER_ID_RE.match(b["server_id"]):
        shape("server_id must be 16 to 64 lowercase hex")
    if not SA1_TOGGLE_RE.match(b["toggle"]):
        shape("toggle must be a switch name like agents_hire")
    if b["toggle"] == "app_core":
        if not isinstance(b.get("core"), str) or not SA1_TOGGLE_RE.match(b["core"]):
            shape("toggle app_core needs core (db, files, thread, mail or sew)")
    elif "core" in b:
        shape("core is only for toggle app_core")
    if "value" not in b:
        shape("body field value is missing")
    if b["value"] is not True:
        shape("value must be true (turning a permission off needs no approval)")


def sa1_check_release(p):
    rc = p["kind"] == SA1_RC_KIND
    def shape(d):
        raise Sa1Refused("shape", "%s: %s" % (p["kind"], d))
    if p["kind_v"] not in (1, 2):
        shape("version %d is not one this reader knows (1, 2)" % p["kind_v"])
    fields = (SA1_RELEASE_FIELDS + (SA1_RELEASE_AC_FIELDS if p["kind_v"] == 2 else ())
              + (SA1_RC_FIELDS if rc else ()))
    b = dict(p["body"])
    for k, _ in p["body"]:
        if k not in fields:
            shape("unexpected body field %s" % k)
    for f in fields:
        if f not in b:
            shape("body field %s is missing" % f)
    if rc:
        if not isinstance(b["version"], str) or not is_rc(b["version"]):
            shape("version must be a release candidate like 0.47.5-rc.1")
        if b["test_release"] != RC_LABEL:
            shape("test_release must say %r" % RC_LABEL)
    elif not isinstance(b["version"], str) or not FINAL_VERSION_RE.match(b["version"]):
        shape("version must be like 0.46.13")
    if not isinstance(b["base_commit"], str) or not HEX40_RE.match(b["base_commit"]):
        shape("base_commit must be 40 lowercase hex")
    a = b["assets"]
    if not isinstance(a, list) or not a or not all(ASSET_RE.match(x) for x in a) or len(set(a)) != len(a):
        shape("assets must list one or more file names, each once")
    if not isinstance(b["slots"], list) or not b["slots"] or not all(SLOT_RE.match(x) for x in b["slots"]):
        shape("slots must list one or more key slots")
    # The ac slot (Windows code signing) and v2 come together: the approver is shown
    # what it allows before it is granted.
    if ("ac" in b["slots"]) != (p["kind_v"] == 2):
        shape("the ac slot needs version 2 and its ac fields; version 2 needs the ac slot")
    if p["kind_v"] == 2:
        def text(f, n):
            v = b[f]
            if not isinstance(v, str) or not 1 <= len(v) <= n or not v.isprintable():
                shape("%s must be printable text of 1 to %d characters" % (f, n))
        def whole(f, lo, hi):
            v = b[f]
            if isinstance(v, bool) or not isinstance(v, int) or not lo <= v <= hi:
                shape("%s must be a whole number from %d to %d" % (f, lo, hi))
        text("ac_subject", 128)
        text("ac_unchecked", 300)
        whole("ac_files", 1, 64)
        whole("ac_max_per_role", 1, 9)
    if not all(isinstance(b[f], bool) for f in ("windows", "reapproval", "replacement")):
        shape("windows, reapproval and replacement must be true or false")
    rb = b["replaces_base"]
    if not (rb == "" or (b["replacement"] is True and isinstance(rb, str) and HEX40_RE.match(rb))):
        shape('replaces_base must be "" or, for a replacement, 40 lowercase hex')
    if b["replacement"] is True and b["reapproval"] is True:
        shape("replacement and reapproval are not both true")
    ms = b["max_signatures"]
    if isinstance(ms, bool) or not isinstance(ms, int) or not 1 <= ms <= 100000:
        shape("max_signatures must be a whole number from 1")
    if not isinstance(b["session_until"], str) or sa1_utc(b["session_until"]) is None:
        shape("session_until must be a UTC time")


def sa1_parse_record(b):
    def bad(d):
        raise Sa1Refused("record", d)
    if len(b) > SA1_RECORD_MAX:
        bad("the record is over %d bytes" % SA1_RECORD_MAX)
    try:
        text = b.decode("utf-8")
    except UnicodeDecodeError:
        bad("the record is not UTF-8")
    try:
        v = sa1_json(text)
    except Sa1Refused as e:
        bad("the record is not strict JSON (%s)" % e)
    if not isinstance(v, Sa1Obj):
        bad("the record is not a JSON object")
    for k, _ in v:
        if k not in SA1_RECORD_FIELDS:
            bad("unknown record field %r" % k)
    r = dict(v)
    if type(r.get("v")) is not int or r["v"] != 1:
        bad("the record's v must be 1")
    for f in ("payload_b64", "key_id", "alg", "sig_b64"):
        if not isinstance(r.get(f), str):
            bad("the record's %s is missing or not a string" % f)

    def b64(f, mx):
        s = r[f]
        try:
            raw = base64.b64decode(s, validate=True)
        except Exception:
            bad("%s is not standard base64" % f)
        if base64.b64encode(raw).decode() != s:
            bad("%s is not in standard base64 form" % f)
        if not 1 <= len(raw) <= mx:
            bad("%s is empty or too long" % f)
        return raw
    payload = b64("payload_b64", SA1_MAX)
    if not HEX64_RE.match(r["key_id"]):
        bad("the record's key_id is not 64 lowercase hex")
    if r["alg"] not in ("ES256", "RS256"):
        bad("unknown alg %r" % r["alg"])
    sig = b64("sig_b64", 1024)
    return {"payload": payload, "key_id": r["key_id"], "alg": r["alg"], "sig": sig}


def key_words(key_id):
    assert len(WORDS) == 256 and len(set(WORDS)) == 256
    return " ".join(WORDS[x] for x in bytes.fromhex(key_id)[:6])


def parse_require(s):
    parts = s.split()
    if len(parts) != 2 or parts[0] not in CHECKS or parts[1] not in VIEWS:
        raise Refused("policy: require must be '<check> <view>' (check: %s; view: %s), not %r"
                      % ("/".join(CHECKS), "/".join(VIEWS), s))
    return parts[0], parts[1]


def meets(check, view, req):
    return CHECKS.index(check) >= CHECKS.index(req[0]) and VIEWS.index(view) >= VIEWS.index(req[1])


def approvers_dir(ctx):
    return os.path.join(ctx.etc, APPROVERS)


def load_approvers(ctx):
    """etc/approvers/approvers.tsv (name, person, check, view; tabs) and a
    P-256 <name>.pem per line. Missing folder: no approvers."""
    d = approvers_dir(ctx)
    tsv = os.path.join(d, "approvers.tsv")
    if not os.path.isfile(tsv):
        return []
    out = []
    for n, line in enumerate(open(tsv, encoding="utf-8").read().split("\n"), 1):
        if not line.strip() or line.startswith("#"):
            continue
        cols = line.split("\t")
        if len(cols) not in (4, 5):
            raise Refused("approvers.tsv line %d: want name, person, check, view[, attest] (tab-separated)" % n)
        name, person, check, view = cols[:4]
        attest = cols[4] if len(cols) == 5 else "none"
        if attest not in ("none",) + ENVS:
            raise Refused("approvers.tsv line %d: attest is none, development or production" % n)
        if not APPROVER_NAME_RE.match(name) or name == LEGACY_NAME:
            raise Refused("approvers.tsv line %d: bad name %r" % (n, name))
        if not 1 <= len(person.encode("utf-8")) <= 128 or any(sa1_forbidden(ord(c)) for c in person):
            raise Refused("approvers.tsv line %d: bad person %r" % (n, person))
        if check not in CHECKS or view not in VIEWS:
            raise Refused("approvers.tsv line %d: check is %s, view is %s" % (n, "/".join(CHECKS), "/".join(VIEWS)))
        pem = os.path.join(d, name + ".pem")
        der = spki_from_pem(open(pem).read())
        kid = hashlib.sha256(der).hexdigest()
        if any(a["name"] == name or a["key_id"] == kid for a in out):
            raise Refused("approvers.tsv line %d: %s (or its key) is listed twice" % (n, name))
        out.append({"name": name, "person": person, "check": check, "view": view, "attest": attest, "pem": pem,
                    "key_id": kid})
    return out


def release_require(pol):
    return parse_require(pol["require"])


def sa1_approvers(ctx, pol):
    """The enrolled approver keys that meet the policy's require and
    require_attest lines (releases: an App Attest production key)."""
    req = release_require(pol)
    return [a for a in load_approvers(ctx)
            if meets(a["check"], a["view"], req) and env_rank(a["attest"]) >= env_rank(pol["require_attest"])]


def legacy_open(ctx, pol):
    """The Mac's K2 Release Approve key may open a session: it is enrolled, and
    either it meets the policy or no key that meets it is enrolled yet (until
    the phone is enrolled, today's Mac Touch ID keeps working)."""
    if not os.path.isfile(os.path.join(ctx.etc, "approver.pem")):
        return False
    return meets(LEGACY_CHECK, LEGACY_VIEW, release_require(pol)) or not sa1_approvers(ctx, pol)


def rp_name():
    host = re.sub(r"[^A-Za-z0-9-]", "-", os.uname().nodename.split(".")[0])[:63] or "mac"
    return "k2sign@" + host


def sa1_payload(ctx, pol, keys, version, base, assets, windows, reapprove, replace, replaces_base, nonce, now):
    persons = sorted({a["person"] for a in keys})
    if len(persons) != 1:
        raise Refused("the approver keys that meet require (%s) belong to %s: one person approves a release; "
                      "remove the others (k2sign-admin remove-approver) or ask for one"
                      % (pol["require"], ", ".join(persons)))
    # The same slots and budget as the Mac's challenge (add_ac_to_challenge): with
    # Windows code signing on, the ac slot, its budget and what it allows (v2).
    grant = {"version": version, "assets": assets, "windows": windows, "slots": ["u1", "u2"],
             "max_signatures": len(assets) * 2 + 4}
    add_ac_to_challenge(pol, grant)
    body = {
        "version": version, "base_commit": base, "assets": assets, "slots": grant["slots"],
        "windows": windows, "reapproval": reapprove, "replacement": replace,
        "replaces_base": replaces_base or "", "max_signatures": grant["max_signatures"],
        "session_until": iso(now + int(pol["session_hours"]) * 3600),
    }
    if "ac" in grant["slots"]:
        body.update({"ac_subject": grant["ac_subject"], "ac_files": grant["ac_files"],
                     "ac_max_per_role": grant["ac_max_per_role"], "ac_unchecked": grant["ac_unchecked"]})
    if is_rc(version):
        body["test_release"] = RC_LABEL
    obj = {
        "kind": sa1_release_kind(version), "kind_v": 2 if "ac" in grant["slots"] else 1, "rp": rp_name(),
        "approver": persons[0],
        "approver_keys": [a["key_id"] for a in keys], "nonce": nonce,
        "issued": iso(now), "answer_by": iso(now + int(pol["challenge_minutes"]) * 60),
        "body": body,
    }
    payload = SA1_PREFIX + json.dumps(obj, separators=(",", ":"), ensure_ascii=False).encode("utf-8")
    sa1_parse_payload(payload)  # never issue bytes a device would refuse
    return payload


def sa1_check(ctx, approvers, r, stored, need, d):
    """The relying party's check (PRD §7, contract §9) in its order. need:
    rp, kind, nonce (None skips one), check, view and attest (the weakest
    accepted; attest None or "none" takes any key), now. stored: the bytes this relying party kept (None: the record's own).
    Returns (payload, approver)."""
    if stored is not None and r["payload"] != stored:
        raise Sa1Refused("payload_mismatch", "the record's bytes are not the ones issued for this request")
    data_bytes = stored if stored is not None else r["payload"]
    p = sa1_parse_payload(data_bytes)
    k = next((a for a in approvers if a["key_id"] == r["key_id"]), None)
    if k is None:
        raise Sa1Refused("unknown_key", "key %s is not an enrolled approver (k2sign-admin list-approvers)" % r["key_id"])
    if r["alg"] != "ES256":
        raise Sa1Refused("alg_mismatch", "the record says %s but %s is a P-256 (ES256) key" % (r["alg"], k["name"]))
    data, sig = os.path.join(d, "payload.bin"), os.path.join(d, "sig.der")
    write_file(ctx, data, data_bytes)
    write_file(ctx, sig, r["sig"])
    rc, out, err = run([OPENSSL, "dgst", "-sha256", "-verify", k["pem"], "-signature", sig, data])
    for f in (data, sig):
        os.unlink(f)
    if not (rc == 0 and out.strip() == b"Verified OK"):
        raise Sa1Refused("bad_signature", "the signature does not verify with key %s" % k["name"])
    if k["key_id"] not in p["approver_keys"]:
        raise Sa1Refused("key_not_listed", "key %s is not in the payload's approver_keys" % k["name"])
    if p["approver"] != k["person"]:
        raise Sa1Refused("wrong_approver", "key %s is %s's, but the payload asks %s" % (k["name"], k["person"], p["approver"]))
    if need["rp"] is not None and p["rp"] != need["rp"]:
        raise Sa1Refused("wrong_rp", "the payload is for %s, not %s" % (p["rp"], need["rp"]))
    if need["kind"] is not None and p["kind"] != need["kind"]:
        raise Sa1Refused("wrong_kind", "the payload is a %s, not a %s" % (p["kind"], need["kind"]))
    if CHECKS.index(k["check"]) < CHECKS.index(need["check"]):
        raise Sa1Refused("weak_check", "key %s is a %s key; %s is required" % (k["name"], k["check"], need["check"]))
    if VIEWS.index(k["view"]) < VIEWS.index(need["view"]):
        raise Sa1Refused("weak_view", "key %s has view %s; %s is required" % (k["name"], k["view"], need["view"]))
    if env_rank(k.get("attest")) < env_rank(need.get("attest")):
        raise Sa1Refused("not_attested", "key %s was attested as %s; %s is required"
                         % (k["name"], k.get("attest") or "none", need.get("attest") or "none"))
    if p["issued_at"] > need["now"] + SA1_ISSUED_SKEW:
        raise Sa1Refused("issued_future", "issued %s is ahead of this clock" % p["issued"])
    if need["now"] > p["answer_by_at"]:
        raise Sa1Refused("expired", "answer_by %s has passed" % p["answer_by"])
    if need["nonce"] is not None and p["nonce"] != need["nonce"]:
        raise Sa1Refused("wrong_nonce", "the payload's nonce is %s, not %s" % (p["nonce"], need["nonce"]))
    return p, k


def sa1_release_kind(version):
    """k2.release, or k2.release-rc for a release candidate (SA1_RC_KIND)."""
    return SA1_RC_KIND if is_rc(version) else "k2.release"


def sa1_verify(ctx, pol, r, stored, nonce, d, kind="k2.release"):
    """k2sign's own check: its keys, its name, the release kind it issued
    (sa1_release_kind), the policy's require line, its clock, the
    challenge's nonce, the bytes it kept."""
    req = release_require(pol)
    need = {"rp": rp_name(), "kind": kind, "check": req[0], "view": req[1], "attest": pol["require_attest"],
            "now": ctx.now(), "nonce": nonce}
    return sa1_check(ctx, load_approvers(ctx), r, stored, need, d)


# ── App Attest at enrolment (prd-signed-approvals-v1 SA-7; the S0 result) ──
#
# The same check as crates/k2-approve/src/attest.rs, once, when a phone's
# keys are pinned (the leaf certificate lasts three days; the result is
# stored in approvers.tsv's attest column and never re-checked).

K2_PHONE_APP_ID = "36B8R93HXV.com.alakazamlabs.k2so.companion"
ENROL_PREFIX = b"K2-APPROVER-ENROL-1\x00"
ENROL_CHALLENGE_HOURS = 24
ENVS = ("development", "production")  # weakest first; "none" is below both
# Apple App Attestation Root CA (crates/k2-approve/fixtures/sa1/apple-app-attest-root.pem;
# a test keeps the two equal). SHA-256 of its DER: 1cb9823b...6242c932.
APPLE_APP_ATTEST_ROOT = """-----BEGIN CERTIFICATE-----
MIICITCCAaegAwIBAgIQC/O+DvHN0uD7jG5yH2IXmDAKBggqhkjOPQQDAzBSMSYw
JAYDVQQDDB1BcHBsZSBBcHAgQXR0ZXN0YXRpb24gUm9vdCBDQTETMBEGA1UECgwK
QXBwbGUgSW5jLjETMBEGA1UECAwKQ2FsaWZvcm5pYTAeFw0yMDAzMTgxODMyNTNa
Fw00NTAzMTUwMDAwMDBaMFIxJjAkBgNVBAMMHUFwcGxlIEFwcCBBdHRlc3RhdGlv
biBSb290IENBMRMwEQYDVQQKDApBcHBsZSBJbmMuMRMwEQYDVQQIDApDYWxpZm9y
bmlhMHYwEAYHKoZIzj0CAQYFK4EEACIDYgAERTHhmLW07ATaFQIEVwTtT4dyctdh
NbJhFs/Ii2FdCgAHGbpphY3+d8qjuDngIN3WVhQUBHAoMeQ/cLiP1sOUtgjqK9au
Yen1mMEvRq9Sk3Jm5X8U62H+xTD3FE9TgS41o0IwQDAPBgNVHRMBAf8EBTADAQH/
MB0GA1UdDgQWBBSskRBTM72+aEH/pwyp5frq5eWKoTAOBgNVHQ8BAf8EBAMCAQYw
CgYIKoZIzj0EAwMDaAAwZQIwQgFGnByvsiVbpTKwSga0kP0e8EeDS4+sQmTvb7vn
53O5+FRXgeLhpJ06ysC5PrOyAjEAp5U4xDgEgllF7En3VcE3iexZZtKeYnpqtijV
oyFraWVIyd/dganmrduC1bmTBGwD
-----END CERTIFICATE-----
"""
APPLE_APP_ATTEST_ROOT_SHA256 = "1cb9823ba28ba6ad2d33a006941de2ae4f513ef1d4e831b9f7e0fa7b6242c932"
OID_AA_NONCE = bytes.fromhex("2a864886f763640802")
OID_ECDSA_SHA256 = bytes.fromhex("2a8648ce3d040302")
OID_ECDSA_SHA384 = bytes.fromhex("2a8648ce3d040303")
OID_P256 = bytes.fromhex("2a8648ce3d030107")


def env_rank(e):
    return -1 if e in (None, "none") else ENVS.index(e)


def aa_cbor(b, i=0, depth=0):
    if depth > 8:
        raise Refused("attestation: CBOR nested too deep")
    if i >= len(b):
        raise Refused("attestation: CBOR cut short")
    ib = b[i]
    mt, ai = ib >> 5, ib & 31
    i += 1
    if ai < 24:
        n = ai
    elif ai <= 27:
        ln = 1 << (ai - 24)
        if i + ln > len(b):
            raise Refused("attestation: CBOR cut short")
        n = int.from_bytes(b[i:i + ln], "big")
        i += ln
    else:
        raise Refused("attestation: indefinite CBOR lengths are not read")
    if mt == 0:
        return n, i
    if mt in (2, 3):
        if i + n > len(b):
            raise Refused("attestation: CBOR cut short")
        v = b[i:i + n]
        return (v if mt == 2 else v.decode("utf-8")), i + n
    if mt in (4, 5):
        if n > 64:
            raise Refused("attestation: CBOR too long")
        if mt == 4:
            out = []
            for _ in range(n):
                x, i = aa_cbor(b, i, depth + 1)
                out.append(x)
            return out, i
        out = {}
        for _ in range(n):
            k, i = aa_cbor(b, i, depth + 1)
            x, i = aa_cbor(b, i, depth + 1)
            out[k] = x
        return out, i
    raise Refused("attestation: a CBOR type it never holds")


def aa_der(b, i):
    """(tag, contents, whole element, next index)."""
    if i + 2 > len(b):
        raise Refused("certificate: DER cut short")
    start, tag, first = i, b[i], b[i + 1]
    i += 2
    if first < 0x80:
        ln = first
    else:
        nb = first & 0x7F
        if nb == 0 or nb > 3 or i + nb > len(b):
            raise Refused("certificate: DER length")
        ln = int.from_bytes(b[i:i + nb], "big")
        i += nb
    if i + ln > len(b):
        raise Refused("certificate: DER cut short")
    return tag, b[i:i + ln], b[start:i + ln], i + ln


def aa_der_all(b):
    out, i = [], 0
    while i < len(b):
        t, v, w, i = aa_der(b, i)
        out.append((t, v, w))
    return out


def aa_time(tag, v):
    s = v.decode("ascii")
    if tag == 0x17 and len(s) == 13:
        s = ("20" if int(s[:2]) < 50 else "19") + s
    elif not (tag == 0x18 and len(s) == 15):
        raise Refused("certificate: time format")
    if not s.endswith("Z"):
        raise Refused("certificate: time is not UTC")
    return calendar.timegm(time.strptime(s, "%Y%m%d%H%M%SZ"))


def aa_cert(b):
    items = aa_der_all(b)
    if len(items) != 1 or items[0][0] != 0x30:
        raise Refused("certificate: not one DER certificate")
    tbs_t, tbs_body, tbs, alg, sigbits = None, None, None, None, None
    parts = aa_der_all(items[0][1])
    if len(parts) != 3 or parts[0][0] != 0x30 or parts[2][0] != 0x03 or parts[2][1][:1] != b"\x00":
        raise Refused("certificate: shape")
    tbs_body, tbs = parts[0][1], parts[0][2]
    alg = aa_der_all(parts[1][1])[0][1]
    sig = parts[2][1][1:]
    f = aa_der_all(tbs_body)
    off = 1 if f[0][0] == 0xA0 else 0
    validity = aa_der_all(f[off + 3][1])
    spki_parts = aa_der_all(f[off + 5][1])
    curve = aa_der_all(spki_parts[0][1])[1][1]
    bits = spki_parts[1][1]
    if spki_parts[1][0] != 0x03 or bits[:2] != b"\x00\x04":
        raise Refused("certificate: the key is not an uncompressed EC point")
    exts = {}
    for t, v, _ in f[off + 6:]:
        if t != 0xA3:
            continue
        for _, one, _ in aa_der_all(aa_der_all(v)[0][1]):
            e = aa_der_all(one)
            exts[e[0][1]] = e[-1][1]
    return {"tbs": tbs, "alg": alg, "sig": sig, "spki": f[off + 5][2], "curve": curve, "point": bits[1:],
            "not_before": aa_time(validity[0][0], validity[0][1]), "not_after": aa_time(validity[1][0], validity[1][1]),
            "exts": exts}


def aa_signed_by(ctx, child, parent, d, name):
    digest = {OID_ECDSA_SHA256: "-sha256", OID_ECDSA_SHA384: "-sha384"}.get(child["alg"])
    if digest is None:
        raise Refused("attestation: the %s's signature algorithm is not ECDSA SHA-256/384" % name)
    pub, tbs, sig = (os.path.join(d, "%s.%s" % (name, x)) for x in ("pub.pem", "tbs.der", "sig.der"))
    write_file(ctx, pub, pem_of_spki(parent["spki"]))
    write_file(ctx, tbs, child["tbs"])
    write_file(ctx, sig, child["sig"])
    rc, out, err = run([OPENSSL, "dgst", digest, "-verify", pub, "-signature", sig, tbs])
    if not (rc == 0 and out.strip() == b"Verified OK"):
        raise Refused("attestation: the %s certificate's signature does not verify" % name)


def verify_app_attest(ctx, attestation, client_data, key_id_b64, app_id, now, d):
    """Returns {"environment", "verified_at", "leaf_not_after"}; raises Refused."""
    try:
        key_id = base64.b64decode(key_id_b64, validate=True)
    except Exception:
        raise Refused("the App Attest key id is not base64")
    if len(key_id) != 32:
        raise Refused("the App Attest key id is not 32 bytes")
    try:
        top, end = aa_cbor(attestation)
    except (UnicodeDecodeError, IndexError):
        raise Refused("attestation: not CBOR")
    if end != len(attestation) or not isinstance(top, dict):
        raise Refused("attestation: not one CBOR map")
    if top.get("fmt") != "apple-appattest":
        raise Refused("attestation: fmt is not apple-appattest")
    auth, stmt = top.get("authData"), top.get("attStmt")
    if not isinstance(auth, bytes) or not isinstance(stmt, dict) or not isinstance(stmt.get("x5c"), list):
        raise Refused("attestation: no authData or x5c")
    x5c = stmt["x5c"]
    if len(x5c) != 2 or not all(isinstance(c, bytes) for c in x5c):
        raise Refused("attestation: x5c must be the leaf and Apple's intermediate")
    m = re.search(r"-----BEGIN CERTIFICATE-----(.*?)-----END CERTIFICATE-----", APPLE_APP_ATTEST_ROOT, re.S)
    root_der = base64.b64decode("".join(m.group(1).split()))
    if hashlib.sha256(root_der).hexdigest() != APPLE_APP_ATTEST_ROOT_SHA256:
        raise Refused("internal: the pinned Apple root does not match its hash")
    try:
        root, leaf, inter = aa_cert(root_der), aa_cert(x5c[0]), aa_cert(x5c[1])
    except (IndexError, ValueError, UnicodeDecodeError):
        raise Refused("attestation: a certificate is malformed")
    aa_signed_by(ctx, inter, root, d, "intermediate")
    aa_signed_by(ctx, leaf, inter, d, "leaf")
    for name, c in (("root", root), ("intermediate", inter), ("leaf", leaf)):
        if not c["not_before"] <= now <= c["not_after"]:
            raise Refused("attestation: the %s certificate is not valid now (the leaf lasts 3 days: attest again)" % name)
    if leaf["curve"] != OID_P256 or len(leaf["point"]) != 65:
        raise Refused("attestation: the leaf key is not P-256")
    ext = leaf["exts"].get(OID_AA_NONCE)
    if ext is None:
        raise Refused("attestation: no nonce extension")
    try:
        seq = aa_der_all(ext)[0][1]
        tagged = aa_der_all(seq)[0]
        inner = aa_der_all(tagged[1])[0]
    except (IndexError, Refused):
        raise Refused("attestation: the nonce extension is malformed")
    if tagged[0] != 0xA1 or inner[0] != 0x04 or len(inner[1]) != 32:
        raise Refused("attestation: the nonce extension is malformed")
    if inner[1] != hashlib.sha256(auth + hashlib.sha256(client_data).digest()).digest():
        raise Refused("attestation: the nonce is not SHA-256(authData || SHA-256(clientData)): it was made for other data")
    if hashlib.sha256(leaf["point"]).digest() != key_id:
        raise Refused("attestation: the leaf's key is not the App Attest key named")
    if len(auth) < 87:
        raise Refused("attestation: authData is too short")
    if auth[:32] != hashlib.sha256(app_id.encode()).digest():
        raise Refused("attestation: rpIdHash is not SHA-256(%s): another app made it" % app_id)
    if auth[33:37] != b"\x00\x00\x00\x00":
        raise Refused("attestation: signCount is not 0")
    aaguid = auth[37:53]
    if aaguid == b"appattestdevelop":
        env = "development"
    elif aaguid == b"appattest" + b"\x00" * 7:
        env = "production"
    else:
        raise Refused("attestation: unknown AAGUID")
    if int.from_bytes(auth[53:55], "big") != 32 or auth[55:87] != key_id:
        raise Refused("attestation: credentialId is not the App Attest key id")
    return {"environment": env, "verified_at": now, "leaf_not_after": leaf["not_after"]}


def parse_enrol_client_data(cd):
    if not cd.startswith(ENROL_PREFIX):
        raise Refused("enrolment data does not start with K2-APPROVER-ENROL-1 and a zero byte")
    rest = cd[len(ENROL_PREFIX):]
    if len(rest) != 32 + 91 + 91:
        raise Refused("enrolment data must be the 32-byte challenge and two P-256 public keys")
    bio, pas = rest[32:123], rest[123:]
    for name, k in (("biometric", bio), ("passcode", pas)):
        try:
            p256_spki(k)
        except Refused:
            raise Refused("enrolment data: the %s key is not a P-256 public key" % name)
    if bio == pas:
        raise Refused("enrolment data: the two keys are the same key")
    return rest[:32], bio, pas


def enrol_dir(ctx):
    return os.path.join(ctx.state, "enrol-challenges")


def admin_enrol_challenge(ctx, args):
    """A fresh 32-byte challenge for a phone's enrolment (single use)."""
    if args:
        raise Usage("enrol-challenge")
    check_pins(ctx)
    c = secrets.token_bytes(32)
    mkdirs(ctx, enrol_dir(ctx))
    write_file(ctx, os.path.join(enrol_dir(ctx), c.hex() + ".json"), json.dumps({"issued": ctx.now(), "used": False}))
    print(c.hex())
    say("give this challenge to the phone's enrol screen; it is good for %d hours, once" % ENROL_CHALLENGE_HOURS)


def take_enrol_challenge(ctx, challenge):
    path = os.path.join(enrol_dir(ctx), challenge.hex() + ".json")
    if not os.path.isfile(path):
        raise Refused("the enrolment's challenge is not one k2sign-admin enrol-challenge issued")
    rec = read_json(path)
    if rec["used"]:
        raise Refused("the enrolment's challenge was already used")
    if ctx.now() > rec["issued"] + ENROL_CHALLENGE_HOURS * 3600:
        raise Refused("the enrolment's challenge expired (k2sign-admin enrol-challenge for a new one)")
    rec["used"] = True
    write_file(ctx, path, json.dumps(rec))


def read_enrol_bundle(path):
    """The phone's enrolment bundle: {attest_key_id, client_data_b64, attestation_b64}."""
    if not os.path.isabs(path):
        raise Usage("--attest needs an absolute path (the wrapper runs from /)")
    raw = open(path, "rb").read(65537)
    if len(raw) > 65536:
        raise Refused("%s is too large for an enrolment bundle" % path)
    try:
        b = json.loads(raw)
        return (b["attest_key_id"], base64.b64decode(b["client_data_b64"], validate=True),
                base64.b64decode(b["attestation_b64"], validate=True))
    except (ValueError, KeyError, TypeError):
        raise Refused("%s is not an enrolment bundle (attest_key_id, client_data_b64, attestation_b64)" % path)


def verb_challenge(ctx, args):
    # --format sa1: a signed-approval payload (K2-SIGNED-APPROVAL-1) for the
    # enrolled approver keys that meet the policy's require line; otherwise
    # the legacy challenge K2 Release Approve signs (mac-legacy).
    fmt = "legacy"
    if "--format" in args:
        i = args.index("--format")
        if i + 1 >= len(args) or args[i + 1] != "sa1" or args.count("--format") > 1:
            raise Usage("challenge: --format takes sa1")
        fmt = "sa1"
        args = args[:i] + args[i + 2:]
    version, base, assets, windows, reapprove, replace = parse_approval_args(args, "challenge")
    check_pins(ctx)
    pol = load_policy(ctx)
    if pol["approval"] != "on":
        raise Refused("approval is off in the policy: there is nothing to approve")
    if fmt == "sa1":
        keys = sa1_approvers(ctx, pol)
        if not keys:
            raise Refused("no enrolled approver key meets the policy (require = %s, require_attest = %s): enrol one "
                          "with k2sign-admin add-approver (k2sign-admin list-approvers shows them)"
                          % (pol["require"], pol["require_attest"]))
    else:
        if not os.path.isfile(os.path.join(ctx.etc, "approver.pem")):
            raise Refused("no approver key enrolled (k2sign-admin set-approver)")
        if not legacy_open(ctx, pol):
            raise Refused("the Mac approval (%s: %s, %s) does not meet the policy (require = %s), and a key that "
                          "does is enrolled: approve on that device (challenge --format sa1)"
                          % (LEGACY_NAME, LEGACY_CHECK, LEGACY_VIEW, pol["require"]))
    with Locked(ctx):
        state_dirs(ctx)
        check_new_session(ctx, pol, version, base, assets, windows, reapprove, replace)
        now = ctx.now()
        nonce = secrets.token_hex(16)
        old_base = None
        if replace:
            old = load_session(ctx, version)
            old_base = old["base_commit"] if old is not None else None
        if fmt == "sa1":
            payload = sa1_payload(ctx, pol, keys, version, base, assets, windows, reapprove, replace, old_base,
                                  nonce, now)
            rec = {"format": "sa1", "payload_b64": base64.b64encode(payload).decode(), "issued": now, "used": False}
            write_file(ctx, os.path.join(ctx.state, "challenges", nonce + ".json"), json.dumps(rec))
            sys.stdout.flush()
            sys.stdout.buffer.write(payload)
            return
        challenge = {
            "v": 1, "kind": "k2-release-approval", "version": version, "base_commit": base,
            "assets": assets, "slots": ["u1", "u2"], "windows": windows, "reapproval": reapprove,
            "max_signatures": len(assets) * 2 + 4,
            "expires": iso(now + int(pol["session_hours"]) * 3600),
            "nonce": nonce, "issued": iso(now),
        }
        if is_rc(version):
            # Signed with the rest: the Mac's sheet says it is a test release.
            challenge["test_release"] = RC_LABEL
        if replace:
            # Signed with the rest: the sheet shows it, and approve checks the
            # session it replaces is still this one.
            challenge["replacement"] = True
            challenge["replaces_base"] = old_base
        add_ac_to_challenge(pol, challenge)
        text = json.dumps(challenge, sort_keys=True, separators=(",", ":"))
        rec = {"challenge": text, "issued": now, "used": False}
        write_file(ctx, os.path.join(ctx.state, "challenges", nonce + ".json"), json.dumps(rec))
    sys.stdout.write(text)


def openssl_verify(ctx, data_path, sig_path):
    pem = os.path.join(ctx.etc, "approver.pem")
    rc, out, err = run([OPENSSL, "dgst", "-sha256", "-verify", pem, "-signature", sig_path, data_path])
    return rc == 0 and out.strip() == b"Verified OK"


def write_session(ctx, pol, challenge, by, expires=None):
    """expires: the session's end (a signed approval's session_until, which
    the person read on their screen); default now + session_hours."""
    now = ctx.now()
    version = challenge["version"]
    if is_note_approval(challenge["assets"]):
        # Its own file: the release's session and last_version stay as they
        # are. One signature, of the bytes whose sha256 the base names.
        sess = {
            "version": version, "base_commit": challenge["base_commit"], "assets": list(challenge["assets"]),
            "windows": False, "max_signatures": 1, "approved": now, "opened": now,
            "expires": expires if expires is not None else now + int(pol["session_hours"]) * 3600,
            "nonce": challenge["nonce"], "reapproval": False, "by": by, "count": 0, "signed": [], "note": True,
        }
        write_file(ctx, note_session_path(ctx, version), json.dumps(sess, sort_keys=True))
        audit(ctx, version, "NOTE-APPROVED", "u2", SUCCESSOR_ASSET, challenge["base_commit"], detail="by %s" % by)
        return sess
    # "opened": this version's FIRST approval. A re-approval keeps it, so
    # compute receipts from the same release run stay inside the window.
    prev = load_session(ctx, version)
    replacing = bool(challenge.get("replacement"))
    again = prev is not None and challenge["reapproval"]
    opened = int(prev.get("opened", prev["approved"])) if again else now
    last = last_version(ctx)
    st = line_state(ctx, version)
    line, lines = st["line"], st["lines"]
    sess = {
        "version": version, "base_commit": challenge["base_commit"], "assets": challenge["assets"],
        "windows": challenge["windows"], "max_signatures": challenge["max_signatures"],
        "approved": now, "opened": opened,
        "expires": expires if expires is not None else now + int(pol["session_hours"]) * 3600,
        "nonce": challenge["nonce"], "reapproval": challenge["reapproval"], "by": by,
        "count": 0, "signed": [], "slots": challenge.get("slots", ["u1", "u2"]), "ac_signed": {},
        "line": line, "line_kind": line_kind(st),
    }
    # A re-approval keeps what this session's signer already Authenticode-signed:
    # it is what the setup's update signatures are checked against.
    if again:
        sess["ac_signed"] = prev.get("ac_signed", {})
    # "prev_last_version": state/last_version before this version's FIRST
    # approval (null: there was none), so cancel-session can put it back. A
    # re-approval carries it over; a session written before this field
    # existed has none, and cancel-session then needs the admin to name it.
    # "prev_line_last": the same for the version's release line (the last
    # version on it before this version's first approval), which is what
    # cancel-session puts back on a maintenance line.
    aside = None
    if replacing:
        # The replaced session (or none: moved aside by hand) keeps its
        # record; last_version already is this version and stays.
        if prev is not None and "prev_last_version" in prev:
            sess["prev_last_version"] = prev["prev_last_version"]
        if prev is not None and "prev_line_last" in prev:
            sess["prev_line_last"] = prev["prev_line_last"]
        if prev is not None:
            # Kept, not overwritten: a second name for the old file, then the
            # new one renamed over the first (at every moment the session is
            # the old one or the new one).
            # The old session's nonce keeps two replacements in one second apart.
            aside = "%s.json.replaced-%s-%s" % (version, time.strftime("%Y%m%dT%H%M%SZ", time.gmtime(now)),
                                                str(prev.get("nonce", ""))[:8])
            link_var(ctx, session_path(ctx, version), aside)
    elif not again:
        sess["prev_last_version"] = last
        sess["prev_line_last"] = line_last(ctx, line, lines, last)
    else:
        if "prev_last_version" in prev:
            sess["prev_last_version"] = prev["prev_last_version"]
        if "prev_line_last" in prev:
            sess["prev_line_last"] = prev["prev_line_last"]
    try:
        write_file(ctx, session_path(ctx, version), json.dumps(sess, sort_keys=True))
    except BaseException:
        if aside is not None:
            unlink_var(ctx, os.path.join(ctx.state, "sessions", aside))  # the old session stays as it was
        raise
    if replacing:
        audit(ctx, version, "SESSION-REPLACED", detail="old base %s; new base %s; %s" % (
            prev["base_commit"] if prev is not None else "unknown",
            challenge["base_commit"],
            "old session (%s; approved %s; no signatures) kept as sessions/%s" % (
                " ".join(prev["assets"]), iso(int(prev["approved"])), aside)
            if prev is not None else "no session file (moved aside by hand); no signatures"))
    if last is None or vtuple(version) > vtuple(last):
        # A version that starts a newer line: the line it leaves keeps its
        # last version in lines.json (should an admin ever open it as a
        # maintenance line), then last_version moves up as always.
        if last is not None and version_line(last) != line:
            old = version_line(last)
            rec = lines.setdefault(old, {})
            rec["last"] = vmax(rec.get("last"), last)
            save_lines(ctx, lines)
        write_file(ctx, os.path.join(ctx.state, "last_version"), version + "\n")
    elif version_line(last) != line:
        # An older line (a maintenance release; or a re-approval of an older
        # version's session): its own last version moves up, never down.
        rec = lines.setdefault(line, {})
        if rec.get("last") is None or vtuple(version) > vtuple(rec["last"]):
            rec["last"] = version
            save_lines(ctx, lines)
    audit(ctx, version, "APPROVED-BY-ADMIN" if by == "admin" else "APPROVED", detail="base %s; %s; expires %s%s%s%s" % (
        challenge["base_commit"], " ".join(challenge["assets"]), iso(sess["expires"]),
        "; reapproval" if challenge["reapproval"] else "", "" if by == "admin" else "; by %s" % by,
        "; maintenance release on line %s (base on %s)" % (line, line_branch(line))
        if st["maintenance"] is not None else ""))
    return sess


def approve_legacy(ctx, pol, rec, nonce, d):
    """K2 Release Approve's DER signature over the legacy challenge (mac-legacy)."""
    if not legacy_open(ctx, pol):
        raise Refused("the Mac approval (%s: %s, %s) does not meet the policy (require = %s), and a key that does "
                      "is enrolled: approve on that device" % (LEGACY_NAME, LEGACY_CHECK, LEGACY_VIEW, pol["require"]))
    sig = os.path.join(d, "approval.der")
    n = read_stdin_to(ctx, sig, 1024)
    if n == 0:
        raise Refused("no approval signature on stdin")
    data = os.path.join(d, "challenge.json")
    write_file(ctx, data, rec["challenge"])
    challenge = json.loads(rec["challenge"])
    if not openssl_verify(ctx, data, sig):
        audit(ctx, challenge["version"], "REFUSED-APPROVAL", detail="signature does not verify; nonce %s" % nonce)
        raise Refused("approval signature does not verify")
    return challenge, "%s:%s:%s" % (LEGACY_NAME, LEGACY_CHECK, LEGACY_VIEW), None


def approve_sa1(ctx, pol, rec, nonce, d):
    """A signed-approval record (stdin) over the payload k2sign issued."""
    stored = base64.b64decode(rec["payload_b64"])
    issued = sa1_parse_payload(stored)
    version = dict(issued["body"])["version"]
    path = os.path.join(d, "record.json")
    try:
        n = read_stdin_to(ctx, path, SA1_RECORD_MAX)
    except Refused:
        raise Sa1Refused("record", "the record is over %d bytes" % SA1_RECORD_MAX)
    if n == 0:
        raise Refused("no approval record on stdin")
    try:
        r = sa1_parse_record(open(path, "rb").read())
        p, k = sa1_verify(ctx, pol, r, stored, nonce, d, kind=sa1_release_kind(version))
    except Sa1Refused as e:
        audit(ctx, version, "REFUSED-APPROVAL", detail="%s; nonce %s" % (e, nonce))
        raise
    b = dict(p["body"])
    challenge = {
        "version": b["version"], "base_commit": b["base_commit"], "assets": b["assets"], "windows": b["windows"],
        "reapproval": b["reapproval"], "max_signatures": b["max_signatures"], "nonce": p["nonce"],
        # The slots the person approved: the ac slot (Windows code signing) only from a
        # v2 payload, which showed them what it allows.
        "slots": list(b["slots"]),
    }
    if b["replacement"]:
        challenge["replacement"] = True
        challenge["replaces_base"] = b["replaces_base"] or None
    return challenge, "%s:%s:%s" % (k["name"], k["check"], k["view"]), sa1_utc(b["session_until"])


def verb_approve(ctx, args):
    record = args.count("--record")
    rest = [a for a in args if a != "--record"]
    if record > 1 or len(rest) != 1 or not NONCE_RE.match(rest[0]):
        raise Usage("approve <nonce> [--record]   (on stdin: K2 Release Approve's DER signature; with --record, "
                    "a signed-approval record for a challenge --format sa1)")
    nonce = rest[0]
    check_pins(ctx)
    pol = load_policy(ctx)
    if pol["approval"] != "on":
        raise Refused("approval is off in the policy")
    with Locked(ctx), Scratch(ctx) as d:
        state_dirs(ctx)
        cpath = os.path.join(ctx.state, "challenges", nonce + ".json")
        if not os.path.exists(cpath):
            raise Refused("unknown challenge %s" % nonce)
        rec = read_json(cpath)
        if rec["used"]:
            raise Refused("challenge already used")
        if ctx.now() > rec["issued"] + int(pol["challenge_minutes"]) * 60:
            raise Refused("challenge expired")
        sa1 = rec.get("format") == "sa1"
        if sa1 and not record:
            raise Refused("challenge %s is a signed-approval challenge: send its record (approve %s --record)"
                          % (nonce, nonce))
        if record and not sa1:
            raise Refused("challenge %s is a K2 Release Approve challenge: send its DER signature (no --record)" % nonce)
        if sa1:
            challenge, by, until = approve_sa1(ctx, pol, rec, nonce, d)
        else:
            challenge, by, until = approve_legacy(ctx, pol, rec, nonce, d)
        rec["used"] = True
        write_file(ctx, cpath, json.dumps(rec))
        # The world may have moved since the challenge (another session).
        replace = bool(challenge.get("replacement"))
        check_new_session(ctx, pol, challenge["version"], challenge["base_commit"], challenge["assets"],
                          challenge["windows"], challenge["reapproval"], replace)
        if replace:
            cur = load_session(ctx, challenge["version"])
            if (cur["base_commit"] if cur is not None else None) != challenge.get("replaces_base"):
                raise Refused("%s's session changed since this replacement challenge was issued: run again"
                              % challenge["version"])
        sess = write_session(ctx, pol, challenge, by, until)
    print(sess["nonce"])
    say("signing session for %s approved until %s (by %s)" % (version_label(sess["version"]), hhmm(sess["expires"]), by))


def verb_keys(ctx, args):
    """The pinned public keys (u1, this Mac's u2, u3): the release side picks
    this Mac's primary from them. Signs nothing."""
    if args:
        raise Usage("keys")
    check_pins(ctx)
    k = load_pubkeys(ctx)
    print(json.dumps({s: ({"line": k[s], "id": b64_key_id(k[s])} if s in k else None) for s in ("u1", "u2", "u3")},
                     sort_keys=True))


def verb_status(ctx, args):
    if len(args) != 1:
        raise Usage("status <version>")
    version = check_version(args[0])
    check_pins(ctx)
    pol = load_policy(ctx)
    sess = load_session(ctx, version)
    st = line_state(ctx, version)
    # last_version: what a new version on this version's release line must
    # be above (the line's own last on a maintenance line; elsewhere
    # state/last_version, as before). global_last_version: state/last_version.
    m = st["maintenance"]
    out = {"version": version, "test_release": is_rc(version), "approval": pol["approval"], "last_version": st["last"], "session": None,
           "ac_enabled": ac_on(pol), "global_last_version": st["glast"],
           "line": {"line": st["line"], "kind": line_kind(st), "newest": st["newest"],
                    "last": line_last(ctx, st["line"], st["lines"], st["glast"]),
                    "branch": line_branch(st["line"]) if m is not None else "main",
                    "from_tag": m["from_tag"] if m is not None else None,
                    "from_commit": m["from_commit"] if m is not None else None}}
    if sess is not None:
        out["session"] = {
            "base_commit": sess["base_commit"], "assets": sess["assets"], "windows": sess["windows"],
            "approved": iso(sess["approved"]), "expires": iso(sess["expires"]),
            "valid": ctx.now() <= sess["expires"], "by": sess["by"], "count": sess["count"],
            "max_signatures": sess["max_signatures"], "reapproval": sess["reapproval"],
            # What this session Authenticode-signed: the release gate checks that every
            # output is in the installer it ships.
            "ac_signed": sess.get("ac_signed", {}),
        }
    apath = os.path.join(ctx.state, "assets", version + ".tsv")
    out["signed"] = open(apath).read().split("\n")[:-1] if os.path.exists(apath) else []
    # Nothing signed under this version and no compute evidence: a new base
    # or asset list may replace its approval (challenge --replace).
    out["unused"] = not unused_problems(ctx, version, sess)
    # Which approvals can open a session now (sign-approve.sh starts each):
    # sa1 = the signed-approval keys that meet require; legacy = the Mac's
    # K2 Release Approve key (until a key that meets require is enrolled).
    out["approvers"] = {"require": pol["require"], "require_attest": pol["require_attest"],
                        "sa1": [a["name"] for a in sa1_approvers(ctx, pol)],
                        "legacy": legacy_open(ctx, pol)}
    cpath = compute_state_path(ctx, version)
    out["compute"] = read_json(cpath)["summary"] if os.path.exists(cpath) else None
    # The last web-bundle manifest signed per brand (the next serial must be above it).
    out["web"] = {}
    for b in WEB_BRANDS:
        last = web_last(ctx, b)
        if last is not None:
            out["web"][b] = {"serial": last["serial"], "release": last.get("release"), "sha256": last["sha256"]}
    print(json.dumps(out, sort_keys=True))


def verb_sign(ctx, args):
    if len(args) != 4:
        raise Usage("sign <u1|u2> <asset> <version> raw|b64   (file bytes on stdin)")
    slot, asset, version, form = args
    if slot not in ("u1", "u2"):
        raise Usage("slot must be u1 or u2")
    check_asset_name(asset)
    check_version(version)
    if form not in ("raw", "b64"):
        raise Usage("form must be raw or b64")
    check_pins(ctx)
    pol = load_policy(ctx)
    if asset == SELF_TEST_ASSET:
        raise Refused("%s is signed by preflight only" % asset)
    if web_manifest_brand(asset) is not None and slot != "u2":
        # The relays trust the update keys only (U2, U3): a U1 signature of a
        # manifest would be a second, older-key copy nobody should accept.
        raise Refused("%s: a web-bundle manifest is signed with U2 only, never %s" % (asset, slot.upper()))
    if asset not in allowed_assets(pol, slot, version):
        raise Refused("asset %s is not signable" % asset)
    with Locked(ctx), Scratch(ctx) as d:
        state_dirs(ctx)
        sess = None
        note = asset == SUCCESSOR_ASSET
        if pol["approval"] == "on":
            sess = load_note_session(ctx, version) if note else load_session(ctx, version)
            if sess is None:
                raise Refused("no approved %s for %s" % ("note approval" if note else "signing session", version))
            if ctx.now() > sess["expires"]:
                raise Refused("the signing session for %s expired at %s; re-approve (release.sh asks)"
                              % (version, hhmm(sess["expires"])))
            if asset not in sess["assets"]:
                raise Refused("%s is not in %s's approved asset list" % (asset, version))
            if asset in windows_assets(pol, version) and not sess["windows"]:
                raise Refused("Windows setup not approved for %s" % version)
        path = os.path.join(d, "in")
        read_stdin_to(ctx, path, int(pol["max_stdin_mb"]) << 20)
        sha = sha256_file(path)
        if note and sess is not None and sha[:40] != sess["base_commit"]:
            audit(ctx, version, "REFUSED-NOTE-HASH", slot, asset, sha, detail="approved %s" % sess["base_commit"])
            raise Refused("this note's sha256 %s is not the one approved (%s…)" % (sha, sess["base_commit"]))
        apath = os.path.join(ctx.state, "assets", version + ".tsv")
        first = {}
        if os.path.exists(apath):
            for line in open(apath).read().splitlines():
                a, s = line.split("\t")
                first[a] = s
        if asset in first and first[asset] != sha:
            audit(ctx, version, "REFUSED-SWAP", slot, asset, sha, detail="already signed as %s" % first[asset])
            raise Refused("REFUSED-SWAP: %s already signed as %s" % (asset, first[asset]))
        key = "%s %s %s" % (slot, asset, sha)
        again = sess is not None and key in sess["signed"]
        if sess is not None and not again and sess["count"] >= sess["max_signatures"]:
            raise Refused("the session for %s reached its %d signatures" % (version, sess["max_signatures"]))
        try:
            check_setup_is_ours(ctx, pol, asset, version, sha, sess)
            web = check_evidence(ctx, pol, slot, asset, version, path, sess, d)
        except Refused as e:
            audit(ctx, version, "REFUSED-EVIDENCE", slot, asset, sha, detail=str(e))
            raise
        text, key_id, tc = sign_and_check(ctx, slot, path, asset, version)
        if web is not None:
            web_record(ctx, web[0], web[1], version, asset, sha)
        if asset not in first:
            append_text(ctx, apath, "%s\t%s\n" % (asset, sha))
        if sess is not None and not again:
            sess["count"] += 1
            sess["signed"].append(key)
            write_file(ctx, note_session_path(ctx, version) if note else session_path(ctx, version),
                       json.dumps(sess, sort_keys=True))
        detail = "re-sign, same bytes" if again else ""
        if web is not None:
            detail = "; ".join(x for x in (detail, "web bundle %s serial %d, %d files" % web) if x)
        audit(ctx, version, "SIGNED", slot, asset, sha, key_id, tc, detail)
    if form == "b64":
        sys.stdout.write(base64.b64encode(text.encode()).decode())
    else:
        sys.stdout.write(text)



def verb_check(ctx, args):
    """A rehearsal's per-file evidence check (release.sh --dry-run; Kessel
    Steward ask, 12-07: 0.47.0's standalone macOS daemon was refused only in
    the real run, because rehearsals skip update-key signing). The file on
    stdin goes through exactly what `sign` runs before it signs (the asset
    rules, the one-sha-per-asset registry, check_setup_is_ours,
    check_evidence) under a stand-in session made of the asset list the real
    approval would carry, and stops there. The checks are the real ones,
    tools and all (codesign, stapler, spctl, hdiutil on a disk image under
    its own name), on the file the rehearsal built.

    Read-only: no key is read, no approval or session is needed, made or
    counted, nothing is registered (no asset registry entry, no web serial),
    nothing is signed; one audit line, under audit/rehearsal (never the
    version's own log, so it never counts as a signature). The Linux files
    are refused: their evidence (GitHub's tag and attestations, or the
    registered K2 Compute evidence) exists only once the release does, and
    compute-rehearse checks the compute builds. So is the Windows setup with
    Authenticode on: its evidence is the session's own record of what this
    signer Authenticode-signed."""
    if len(args) < 4:
        raise Usage("check <u1|u2> <asset> <version> <approved asset>... [--windows]   "
                    "(file bytes on stdin; the asset list the real approval carries)")
    slot, asset, version = args[:3]
    windows = "--windows" in args[3:]
    listed = [a for a in args[3:] if a != "--windows"]
    if slot not in ("u1", "u2"):
        raise Usage("slot must be u1 or u2")
    check_asset_name(asset)
    check_version(version)
    for a in listed:
        check_asset_name(a)
    if len(set(listed)) != len(listed):
        raise Usage("an approved asset is listed twice")
    check_pins(ctx)
    pol = load_policy(ctx)
    if asset == SELF_TEST_ASSET:
        raise Refused("%s is signed by preflight only" % asset)
    if web_manifest_brand(asset) is not None and slot != "u2":
        raise Refused("%s: a web-bundle manifest is signed with U2 only, never %s" % (asset, slot.upper()))
    if asset not in allowed_assets(pol, slot, version):
        raise Refused("asset %s is not signable" % asset)
    if asset in LINUX_BUILT or asset in pol["compute_assets"].split():
        raise Refused("%s: a Linux file's evidence (the tag's attestations, or registered K2 Compute evidence) "
                      "exists only once the release does; compute-rehearse checks the compute builds" % asset)
    if ac_on(pol) and asset in windows_assets(pol, version):
        raise Refused("%s: with Authenticode on, a setup's evidence is the session's record of what this signer "
                      "Authenticode-signed; a rehearsal has none" % asset)
    note = asset == SUCCESSOR_ASSET
    # The note is approved alone (a note approval), the release's files by
    # their list: the session `sign` would load for this file.
    assets = sorted([SUCCESSOR_ASSET] if note else listed)
    if asset not in assets:
        raise Refused("%s is not in the approved asset list given (%s)" % (asset, " ".join(assets) or "none"))
    check_asset_list(pol, version, assets, windows and not note)
    sess = {"version": version, "assets": assets, "windows": windows and not note, "base_commit": None,
            "count": 0, "signed": [], "rehearsal": True}
    if pol["approval"] != "on":
        sess = None  # `sign` passes no session with approval off (soft rollback)
    with Locked(ctx), Scratch(ctx) as d:
        path = os.path.join(d, "in")
        read_stdin_to(ctx, path, int(pol["max_stdin_mb"]) << 20)
        sha = sha256_file(path)
        try:
            reg = read_var(ctx, os.path.join(ctx.state, "assets", version + ".tsv"))
            for line in (reg or b"").decode().splitlines():
                a, s_ = line.split("\t")
                if a == asset and s_ != sha:
                    raise Refused("%s is already signed for %s as %s: the real run would refuse these bytes "
                                  "(REFUSED-SWAP)" % (asset, version, s_))
            check_setup_is_ours(ctx, pol, asset, version, sha, sess)
            check_evidence(ctx, pol, slot, asset, version, path, sess, d)
        except Refused as e:
            audit(ctx, "rehearsal", "REFUSED-EVIDENCE-CHECK", slot, asset, sha, detail="v%s: %s" % (version, e))
            raise
        audit(ctx, "rehearsal", "EVIDENCE-CHECK", slot, asset, sha, detail="v%s: nothing signed" % version)
    print(json.dumps({"ok": True, "check": True, "slot": slot, "asset": asset, "version": version, "sha256": sha},
                     sort_keys=True))
    say("check passed: %s (%s, v%s) passes the evidence checks sign runs before it signs (nothing was signed)"
        % (asset, slot.upper(), version))

# ── Authenticode (prd-windows-authenticode-and-omarchy-listing-v1 §4.5) ────
#
# Windows signatures go through Azure Artifact Signing, called by the pinned jsign
# on a pinned JRE. The Azure credential lives under /var/k2sign/keys and never
# reaches argv, the environment or a log: the signer mints its own token and hands
# jsign a 0600 file. Off until the policy says on (ac.enabled), so the unsigned
# Alpha path keeps working exactly as before.

AC_ROLES = ("frpc", "daemon", "worker", "cli", "nsis-plugin", "gui", "uninstaller", "installer")
# The daemon's document workers, Tauri externalBins beside it (src-tauri/tauri.windows.conf.json):
# each is its own key (worker:<name>), so each may be signed ac.max_per_role times.
AC_WORKERS = ("k2-export", "k2-deckrender", "k2-scenerender")
WIN_TRIPLE = "x86_64-pc-windows-msvc"
# The Windows brands. A release is one brand: the setup the approval names decides which
# (its stem, K2_ or K5_), so a K2 release can't get k5-app.exe signed, nor the other way.
#   setup:  the setup's name prefix (policy windows_assets / k5_windows_assets)
#   gui:    the app's program (Tauri's mainBinaryName: the brand's [package] gui_binary, k5-app,
#           for k5, so it is never confused with the k5.exe command in bin; k2.exe for k2)
#   cli:    whether the build ships the k5 command's program (k5-cli.exe, an externalBin)
#   files:  the files a build hands to the sign command: frpc, the daemon, the 3 workers,
#           the 5 NSIS plugins, the app, the uninstaller, the installer (+ k5-cli)
#   name, url: what the signature says the program is (Windows shows the name in the UAC
#           prompt and the signature's details): the brand's product and site
AC_BRANDS = {
    "k2": {"setup": "K2_", "gui": "k2.exe", "cli": False, "files": 13, "name": "K2", "url": "https://k2.dev",
           "unchecked": "k2.exe, k2-daemon.exe, the 3 document workers, the uninstaller and the installer"},
    "k5": {"setup": "K5_", "gui": "k5-app.exe", "cli": True, "files": 14, "name": "K5", "url": "https://k5.dev",
           "unchecked": "k5-app.exe, k2-daemon.exe, k5-cli.exe, the 3 document workers, the uninstaller and the installer"},
}
AC_SCOPE = "https://codesigning.azure.net/.default"
# jsign's whole run, retries to Azure and the timestamp server included.
JSIGN_TIMEOUT = 300
# The output check hashes up to 200 MB and runs openssl a few times.
FACTS_TIMEOUT = 120
OPENSSL_SIGN_TIMEOUT = 30
# One `ac` call, start to finish, whatever it's stuck in: the lock is released after this.
AC_DEADLINE = 600
ASSERTION_TYPE = "urn:ietf:params:oauth:client-assertion-type:jwt-bearer"
SHA_RE = r"^[0-9a-f]{64}$"


def ac_on(pol):
    return pol["ac.enabled"] == "on"


def ac_brand(version, assets):
    """The Windows brand of a release: the one whose setup (<stem><version>_x64-setup.exe)
    the approval names. Refused when it names none, or both brands' setups."""
    found = [b for b, v in sorted(AC_BRANDS.items()) if "%s%s_x64-setup.exe" % (v["setup"], version) in assets]
    if len(found) != 1:
        raise Refused("this approval names %s Windows setup; Windows code signing needs exactly one brand's (%s)"
                      % ("no" if not found else "more than one", ", ".join(
                          "%s%s_x64-setup.exe" % (v["setup"], version) for _, v in sorted(AC_BRANDS.items()))))
    return found[0]


def ac_setup_name(brand, version):
    return "%s%s_x64-setup.exe" % (AC_BRANDS[brand]["setup"], version)


def add_ac_to_challenge(pol, challenge):
    """One approval covers both kinds of Windows signature. Each file may be signed
    ac.max_per_role times, so the cap grows by that much; the approval sheet names
    the publisher, and the brand's count and unchecked files."""
    if ac_on(pol) and challenge["windows"]:
        b = AC_BRANDS[ac_brand(challenge["version"], challenge["assets"])]
        challenge["slots"] = ["u1", "u2", "ac"]
        challenge["max_signatures"] += b["files"] * int(pol["ac.max_per_role"])
        challenge["ac_subject"] = pol["ac.subject_o"]
        # The sheet's numbers come from here, so the approver can't drift from the signer.
        challenge["ac_files"] = b["files"]
        challenge["ac_unchecked"] = b["unchecked"]
        challenge["ac_max_per_role"] = int(pol["ac.max_per_role"])


def ac_pinned_frpc(pol):
    m = re.match(r"^([0-9.]+):([0-9a-f]{64})$", pol["ac.pinned.frpc"])
    if not m:
        raise Refused("policy: ac.pinned.frpc must be <frp version>:<sha256>")
    return m.group(1), m.group(2)


def ac_pinned_plugins(pol):
    out = {}
    for item in pol["ac.pinned.nsis_plugins"].split():
        m = re.match(r"^([A-Za-z0-9_.-]+\.dll):([0-9a-f]{64})$", item)
        if not m:
            raise Refused("policy: ac.pinned.nsis_plugins has a bad entry %r" % item)
        out[m.group(1)] = m.group(2)
    if not out:
        raise Refused("policy: ac.pinned.nsis_plugins is empty")
    return out


def jre_manifest(root):
    """A line per file of the JRE tree: sha256 and path, or `L target path` for a link."""
    lines = []
    for dirpath, dirs, files in os.walk(root):
        dirs.sort()
        for n in sorted(files + [d for d in dirs if os.path.islink(os.path.join(dirpath, d))]):
            full = os.path.join(dirpath, n)
            rel = os.path.relpath(full, root)
            if os.path.islink(full):
                lines.append("L %s %s" % (os.readlink(full), rel))
            else:
                lines.append("%s %s" % (sha256_file(full), rel))
    return "\n".join(lines) + "\n"


def check_ac_tools(ctx):
    """jsign.jar and the manifest are pinned; the JRE must match the manifest, and in
    production every file of it must be root's alone."""
    jar, man, jre = (os.path.join(ctx.libexec, n) for n in ("jsign.jar", "jre.manifest", "jre"))
    for p in (jar, man, jre):
        if not os.path.exists(p):
            raise Refused("Authenticode tools are not installed: %s is missing (sudo bash scripts/k2sign/install.sh --with-authenticode)" % p)
    if not ctx.test:
        for dirpath, dirs, files in os.walk(jre):
            check_root_owned(ctx, dirpath)
            for n in files:
                st = os.lstat(os.path.join(dirpath, n))
                if st.st_uid != 0 or (not stat.S_ISLNK(st.st_mode) and st.st_mode & 0o022):
                    raise Refused("%s must be owned by root and writable only by root" % os.path.join(dirpath, n))
    if jre_manifest(jre) != open(man).read():
        raise Refused("pins mismatch: jre (its files differ from jre.manifest). Stop and find out why before re-running install.sh --with-authenticode")
    return os.path.join(jre, "Contents", "Home", "bin", "java"), jar


# ── the token ──────────────────────────────────────────────────────────────

def b64u(b):
    return base64.urlsafe_b64encode(b).decode().rstrip("=")


def pem_der(path):
    m = re.search(r"-----BEGIN CERTIFICATE-----(.*?)-----END CERTIFICATE-----", open(path).read(), re.S)
    if not m:
        raise Refused("%s is not a PEM certificate" % path)
    return base64.b64decode("".join(m.group(1).split()))


def azure_paths(ctx):
    return (os.path.join(ctx.keys, n) for n in ("azure.key", "azure.crt", "azure.secret"))


def client_assertion(ctx, pol, url, key, crt):
    """A JWT signed with the key born in this user (PS256, x5t#S256: what Microsoft's
    certificate-credentials page asks for). The key reaches openssl as an open file,
    so even its path stays off argv."""
    now = ctx.now()
    head = {"alg": "PS256", "typ": "JWT", "x5t#S256": b64u(hashlib.sha256(pem_der(crt)).digest())}
    claims = {"aud": url, "iss": pol["ac.client"], "sub": pol["ac.client"], "jti": secrets.token_hex(16),
              "iat": now, "nbf": now, "exp": now + 300}
    enc = lambda o: b64u(json.dumps(o, sort_keys=True, separators=(",", ":")).encode())
    signing = enc(head) + "." + enc(claims)
    fd = os.open(key, os.O_RDONLY)
    try:
        p = subprocess.run([OPENSSL, "dgst", "-sha256", "-binary", "-sign", "/dev/fd/%d" % fd,
                            "-sigopt", "rsa_padding_mode:pss", "-sigopt", "rsa_pss_saltlen:-1"],
                           input=signing.encode(), stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                           env={"PATH": SYS_PATH, "LANG": "C"}, cwd="/", pass_fds=(fd,), timeout=OPENSSL_SIGN_TIMEOUT)
    except subprocess.TimeoutExpired:
        raise Refused("openssl could not sign the Azure client assertion in %d s" % OPENSSL_SIGN_TIMEOUT)
    finally:
        os.close(fd)
    if p.returncode != 0 or not p.stdout:
        raise Refused("could not sign the Azure client assertion (%s)" % first_line(p.stderr))
    return signing + "." + b64u(p.stdout)


def form_encode(fields):
    from urllib.parse import quote
    return "&".join("%s=%s" % (k, quote(v, safe="")) for k, v in fields)


def ac_token(ctx, pol, d):
    """Mint an access token and leave it in a 0600 file in the scratch dir <d>, which
    is removed after the call. The request body is a 0600 file too."""
    key, crt, secret = azure_paths(ctx)
    url = ctx.ac_token_url(pol)
    fields = [("grant_type", "client_credentials"), ("client_id", pol["ac.client"]), ("scope", AC_SCOPE)]
    if os.path.isfile(key) and os.path.isfile(crt):
        if mode_of(key) != 0o600:
            raise Refused("%s must be mode 600" % key)
        fields += [("client_assertion_type", ASSERTION_TYPE), ("client_assertion", client_assertion(ctx, pol, url, key, crt))]
    elif os.path.isfile(secret):
        if mode_of(secret) != 0o600:
            raise Refused("%s must be mode 600" % secret)
        fields += [("client_secret", open(secret).read().strip())]
    else:
        raise Refused("no Azure credential on this Mac (bash scripts/k2sign/sitting.sh ac-key --key U2|U2b --commit <sha>)")
    body = os.path.join(d, "token-request")
    write_file(ctx, body, form_encode(fields))
    proto = "=http" if url.startswith("http://") else "=https"
    rc, out, err = run(["/usr/bin/curl", "-sS", "--fail-with-body", "--proto", proto, "--max-time", "60",
                        "--max-filesize", "1000000", "-H", "Content-Type: application/x-www-form-urlencoded",
                        "--data-binary", "@" + body, url])
    os.unlink(body)
    try:
        answer = json.loads(out)
    except ValueError:
        answer = {}
    if rc != 0 or not isinstance(answer.get("access_token"), str) or not answer["access_token"]:
        # Entra's error text names the app, never a secret.
        why = answer.get("error_description") or answer.get("error") or first_line(err or out)
        raise Refused("could not get an Azure signing token: %s" % first_line(str(why)))
    path = os.path.join(d, "token-" + secrets.token_hex(8))
    write_file(ctx, path, answer["access_token"])
    return path


# ── signing and checking ───────────────────────────────────────────────────

def ac_jsign(ctx, pol, java, jar, token_file, target, d, brand="k2"):
    argv = [java, "-XX:-UsePerfData", "-Djava.io.tmpdir=" + d, "-Duser.home=" + ctx.var, "-jar", jar]
    store = ctx.ac_test_store()
    tsa = ctx.ac_test_tsa() or pol["ac.tsa"]
    if store:
        argv += ["--storetype", "PKCS12", "--keystore", store, "--alias", "fixture"]
    else:
        argv += ["--storetype", "TRUSTEDSIGNING", "--keystore", pol["ac.endpoint"],
                 "--alias", "%s/%s" % (pol["ac.account"], pol["ac.profile"])]
    argv += ["--storepass", "file:" + token_file, "--alg", "SHA-256",
             "--name", AC_BRANDS[brand]["name"], "--url", AC_BRANDS[brand]["url"]]
    if tsa != "none":
        argv += ["--tsaurl", tsa, "--tsmode", "RFC3161", "--tsretries", "3", "--tsretrywait", "5"]
    rc, out, err = run_env(argv + [target], {"PATH": SYS_PATH, "LANG": "C", "HOME": ctx.var}, timeout=JSIGN_TIMEOUT)
    if rc != 0:
        text = (err + out).decode(errors="replace").strip().splitlines()
        raise Refused("jsign could not sign (%s)" % (text[-1][:300] if text else "exit %d" % rc))


def ac_header(ctx, path):
    """Machine type and whether it's signed, from the PE headers only. An input file is
    the box's to choose, so it never reaches the DER parser or openssl."""
    rc, out, err = run([sys.executable, "-I", os.path.join(ctx.libexec, "authenticode.py"), "header", path], timeout=FACTS_TIMEOUT)
    if rc == 3:
        raise Refused("%s" % first_line(err))
    if rc != 0:
        raise Refused("could not read the PE headers (%s)" % first_line(err or out))
    return json.loads(out)


def ac_facts(ctx, path, d):
    """The signature on a file jsign just wrote: its certificate table is jsign's."""
    argv = [sys.executable, "-I", os.path.join(ctx.libexec, "authenticode.py"), "facts", path, "--openssl", OPENSSL,
            "--tmp", d, "--roots", os.path.join(ctx.etc, "ac-roots.pem")]
    rc, out, err = run(argv, timeout=FACTS_TIMEOUT)
    if rc == 3:
        raise Refused("%s" % first_line(err))
    if rc != 0:
        raise Refused("could not read the signature (%s)" % first_line(err or out))
    return json.loads(out)


def ac_check_output(ctx, pol, inp, signed, d):
    """Every signature is checked here before anyone sees it."""
    f = ac_facts(ctx, signed, d)
    if not f["signed"]:
        raise Refused("jsign left the file unsigned")
    if f["problems"]:
        raise Refused(f["problems"][0])
    want = pol["ac.subject_o"]
    if f["subject_o"] != want:
        raise Refused("signature subject is O=%s, expected O=%s (Azure's certificate profile and ac.subject_o in the policy disagree; nothing was returned)" % (f["subject_o"], want))
    if not str(f["issuer_cn"] or "").startswith(pol["ac.issuer_prefix"]):
        raise Refused("signature issuer is %s, expected a %s certificate" % (f["issuer_cn"], pol["ac.issuer_prefix"]))
    if not f["code_signing"]:
        raise Refused("the signing certificate does not allow code signing")
    if not f["timestamp"]:
        raise Refused("no timestamp countersignature")
    rc, out, err = run([sys.executable, "-I", os.path.join(ctx.libexec, "authenticode.py"), "same-but-signature", inp, signed],
                       timeout=FACTS_TIMEOUT)
    if rc != 0:
        raise Refused("the signed file is not the input plus a signature: %s" % first_line(err))
    return f


def product_version(path):
    """The ProductVersion string in the file's version resource."""
    b = open(path, "rb").read()
    key = "ProductVersion".encode("utf-16-le") + b"\0\0"
    out = []
    i = b.find(key)
    # A version is short: don't walk far after each hit, or a file full of the key
    # could keep this busy for hours.
    while i >= 0 and len(out) < 64:
        j = i + len(key)
        limit = min(len(b) - 1, j + 16)
        while j < limit and b[j:j + 2] == b"\0\0":
            j += 2
        k = j
        limit = min(len(b) - 1, j + 64)
        while k < limit and b[k:k + 2] != b"\0\0":
            k += 2
        out.append(b[j:k].decode("utf-16-le", "replace"))
        i = b.find(key, i + 1)
    return out


def ac_check_pin(pol, role, name, path):
    """frpc and the NSIS plugins are exact known bytes (strong evidence). Checked before
    anything else reads the file: bytes that match have nothing hostile in them."""
    if role == "frpc":
        ver, sha = ac_pinned_frpc(pol)
        got = sha256_file(path)
        if got != sha:
            raise Refused("frpc.exe is not the pinned frp %s build (%s)" % (ver, got))
    elif role == "nsis-plugin":
        pins = ac_pinned_plugins(pol)
        if name not in pins or sha256_file(path) != pins[name]:
            raise Refused("%s does not match a pinned NSIS plugin" % name)


def ac_cli_name(name):
    """The k5 command's program: k5-cli.exe, or Tauri's staged
    k5-cli-x86_64-pc-windows-msvc.exe."""
    return name in ("k5-cli.exe", "k5-cli-%s.exe" % WIN_TRIPLE)


def ac_worker(name):
    """The worker a file name stands for: k2-export.exe or Tauri's staged
    k2-export-x86_64-pc-windows-msvc.exe -> k2-export. None for anything else."""
    for w in AC_WORKERS:
        if name in ("%s.exe" % w, "%s-%s.exe" % (w, WIN_TRIPLE)):
            return w
    return None


def ac_evidence(ctx, pol, role, name, version, path, machine, brand="k2"):
    """What the signer can say about the unpinned files by itself. All of it is weak: a
    compromised build box can write a marker, a version resource or an NSIS header into
    any program. That leaves 7 keys at 2 sets of bytes each (gui, daemon, the 3 workers,
    uninstaller, installer), 8 for the k5 brand (k5-cli too): up to 16 arbitrary programs
    per release can be signed in the publisher's name, during an approved session. The
    cap bounds that, the audit log records it, and the release gate's check that every
    signature ended up in the shipped installer is what raises the alarm."""
    if role == "daemon":
        if machine != "x64":
            raise Refused("k2-daemon.exe is a %s PE, not x64" % machine)
        markers = MARKER_RE.findall(open(path, "rb").read())
        want = (version.encode(), b"windows", b"x86_64")
        if markers != [want]:
            raise Refused("expected exactly one K2_DAEMON_BUILD marker for %s os=windows, found %d"
                          % (version, markers.count(want)))
    elif role == "cli":
        if not AC_BRANDS[brand]["cli"]:
            raise Refused("a %s release ships no k5-cli.exe" % brand.upper())
        if not ac_cli_name(name):
            raise Refused("%s is not the k5 command's program (k5-cli.exe)" % name)
        if machine != "x64":
            raise Refused("%s is a %s PE, not x64" % (name, machine))
        with open(path, "rb") as f:
            marks = sorted({m.decode() for m in K5_MARK_RE.findall(f.read())})
        if marks != [version]:
            raise Refused("k5-cli.exe carries K5_CLI_VERSION %s, the session is %s" % (", ".join(marks) or "none", version))
    elif role == "worker":
        if ac_worker(name) is None:
            raise Refused("%s is not one of the daemon's workers (%s)" % (name, ", ".join(AC_WORKERS)))
        if machine != "x64":
            raise Refused("%s is a %s PE, not x64" % (name, machine))
    elif role == "gui":
        gui = AC_BRANDS[brand]["gui"]
        if name != gui:
            raise Refused("the app of a %s release is %s, not %s" % (brand.upper(), gui, name))
        if machine != "x64":
            raise Refused("%s is a %s PE, not x64" % (gui, machine))
        # The bytes after that key elsewhere in a real k2.exe aren't versions, so only
        # what reads as a version counts.
        got = [v for v in product_version(path) if re.match(r"^[0-9]+(\.[0-9]+){1,3}(-rc\.[1-9][0-9]*)?$", v)]
        if not got or any(v not in (version, version + ".0") for v in got):
            raise Refused("%s's ProductVersion is %s, the session is %s" % (gui, ", ".join(got) or "missing", version))
    elif role in ("uninstaller", "installer"):
        if machine != "x86":
            raise Refused("the %s is a %s PE, not the x86 NSIS stub" % (role, machine))
        if role == "installer" and name != ac_setup_name(brand, version):
            raise Refused("the installer is named %s, the session is %s" % (name, version))
        pe_evidence(name, path)


def ac_key(role, name):
    if role == "nsis-plugin":
        return "nsis-plugin:%s" % name
    if role == "worker":
        return "worker:%s" % (ac_worker(name) or name)
    return role


class Deadline:
    """One `ac` call can't outlast this, whatever it's stuck in: the exception unwinds
    through the lock and kills any tool still running."""

    def __init__(self, ctx, what):
        self.seconds = AC_DEADLINE
        if ctx.test and os.environ.get("K2SIGN_TEST_AC_DEADLINE"):
            self.seconds = int(os.environ["K2SIGN_TEST_AC_DEADLINE"])
        self.what = what

    def _fire(self, *a):
        raise Refused("%s took longer than %d s; nothing was returned" % (self.what, self.seconds))

    def __enter__(self):
        signal.signal(signal.SIGALRM, self._fire)
        signal.alarm(self.seconds)
        return self

    def __exit__(self, *a):
        signal.alarm(0)


def verb_ac(ctx, args):
    """The file on stdin comes back on stdout, signed. Nothing is written to stdout
    until every check has passed."""
    if len(args) not in (2, 3):
        raise Usage("ac <role> <version> [<file name>]   (file bytes on stdin; roles: %s)" % " ".join(AC_ROLES))
    role, version = args[0], check_version(args[1])
    if role not in AC_ROLES:
        raise Usage("role must be one of: %s" % " ".join(AC_ROLES))
    # gui and installer default to the brand's names once the session is known.
    defaults = {"frpc": "frpc.exe", "daemon": "k2-daemon.exe", "uninstaller": "uninstall.exe", "cli": "k5-cli.exe"}
    if len(args) == 3:
        name = check_asset_name(args[2])
    elif role in ("nsis-plugin", "worker"):
        raise Usage("ac %s <version> <file name>" % role)
    else:
        name = defaults.get(role)
    if role == "worker" and ac_worker(name) is None:
        raise Refused("%s is not one of the daemon's workers (%s)" % (name, ", ".join(AC_WORKERS)))
    check_pins(ctx)
    pol = load_policy(ctx)
    if not ac_on(pol):
        raise Refused("Authenticode is off in the signer's policy (ac.enabled)")
    check_var(ctx)
    java, jar = check_ac_tools(ctx)
    with Deadline(ctx, "signing %s" % name), Locked(ctx), Scratch(ctx) as d:
        state_dirs(ctx)
        sess = load_session(ctx, version)
        if sess is None:
            raise Refused("no approved signing session for %s (release.sh opens one at Step 0.46, with Windows on)" % version)
        if ctx.now() > sess["expires"]:
            raise Refused("the signing session for %s expired at %s; re-approve (release.sh asks)"
                          % (version, hhmm(sess["expires"])))
        if not sess["windows"] or "ac" not in sess.get("slots", []):
            raise Refused("Windows not approved for %s (this session's approval doesn't cover Windows code signing; it needs a new approval, with Windows on)" % version)
        if sess["count"] >= sess["max_signatures"]:
            raise Refused("the session for %s reached its %d signatures" % (version, sess["max_signatures"]))
        brand = ac_brand(version, sess["assets"])
        if name is None:
            name = AC_BRANDS[brand]["gui"] if role == "gui" else ac_setup_name(brand, version)
        # jsign goes by the file's extension, whatever name makensis gave its temp file.
        inp = os.path.join(d, "in.exe")
        read_stdin_to(ctx, inp, int(pol["max_stdin_mb"]) << 20)
        sha = sha256_file(inp)
        akey = ac_key(role, name)
        done = sess.setdefault("ac_signed", {}).setdefault(akey, [])
        new_bytes = not any(e["in"] == sha for e in done)
        limit = int(pol["ac.max_per_role"])
        if new_bytes and len(done) >= limit:
            audit(ctx, version, "REFUSED-SWAP", "ac", akey, sha, detail="already signed %d sets of bytes" % len(done))
            raise Refused(("REFUSED-SWAP: %s already signed twice for %s" % (akey, version) if limit == 2 else
                           "REFUSED-SWAP: %s already signed %d times for %s" % (akey, limit, version))
                          + " (that many different builds of it: send one of those again, or make a new version)")
        try:
            ac_check_pin(pol, role, name, inp)
            head = ac_header(ctx, inp)
            if head["signed"]:
                raise Refused("%s already has an Authenticode signature; this signer signs only unsigned files" % name)
            ac_evidence(ctx, pol, role, name, version, inp, head["machine"], brand)
        except Refused as e:
            audit(ctx, version, "REFUSED-EVIDENCE", "ac", akey, sha, detail=str(e))
            raise
        if new_bytes and done:
            audit(ctx, version, "AC-RESIGN-NEW-BYTES", "ac", akey, sha, detail="was %s" % done[0]["in"])
        out = os.path.join(d, "signed.exe")
        shutil.copyfile(inp, out)
        token = ac_token(ctx, pol, d)
        try:
            ac_jsign(ctx, pol, java, jar, token, out, d, brand)
        finally:
            os.unlink(token)
        try:
            facts = ac_check_output(ctx, pol, inp, out, d)
        except Refused as e:
            audit(ctx, version, "REFUSED-OUTPUT", "ac", akey, sha, detail=str(e))
            raise
        out_sha = sha256_file(out)
        if new_bytes:
            done.append({"in": sha, "out": [out_sha]})
        else:
            next(e for e in done if e["in"] == sha)["out"].append(out_sha)
        sess["count"] += 1
        write_file(ctx, session_path(ctx, version), json.dumps(sess, sort_keys=True))
        audit(ctx, version, "SIGNED", "ac", akey, sha, tc=facts["subject_o"],
              detail=("out %s" % out_sha) + ("" if new_bytes else "; re-sign, same bytes"))
        with open(out, "rb") as f_out:
            shutil.copyfileobj(f_out, sys.stdout.buffer)
        sys.stdout.buffer.flush()


def check_setup_is_ours(ctx, pol, asset, version, sha, sess):
    """With Authenticode on, the update signatures of the setup must cover exactly the
    bytes this signer just Authenticode-signed: what users download. Stronger than the
    header check alone."""
    if not ac_on(pol) or asset not in windows_assets(pol, version):
        return
    outs = []
    if sess is not None:
        for e in sess.get("ac_signed", {}).get("installer", []):
            outs += e["out"]
    if sha not in outs:
        raise Refused("setup is not the installer this signer Authenticode-signed")


def stub_pe():
    """A fixed, harmless x64 PE that does nothing: all ac-selfcheck ever signs."""
    dos = bytearray(64)
    dos[0:2] = b"MZ"
    struct.pack_into("<I", dos, 0x3C, 64)
    coff = b"PE\0\0" + struct.pack("<HHIIIHH", 0x8664, 1, 0, 0, 0, 240, 0x0022)
    opt = bytearray(240)
    struct.pack_into("<H", opt, 0, 0x20B)
    struct.pack_into("<I", opt, 16, 0x1000)     # AddressOfEntryPoint
    struct.pack_into("<I", opt, 20, 0x1000)     # BaseOfCode
    struct.pack_into("<Q", opt, 24, 0x140000000)
    struct.pack_into("<II", opt, 32, 0x1000, 0x200)  # section and file alignment
    struct.pack_into("<HH", opt, 48, 6, 0)      # subsystem version
    struct.pack_into("<II", opt, 56, 0x2000, 0x200)  # image and header size
    struct.pack_into("<H", opt, 68, 3)          # console subsystem
    struct.pack_into("<I", opt, 108, 16)        # data directories
    sect = bytearray(40)
    sect[0:5] = b".text"
    struct.pack_into("<IIII", sect, 8, 1, 0x1000, 0x200, 0x200)
    struct.pack_into("<I", sect, 36, 0x60000020)
    head = bytes(dos) + coff + bytes(opt) + bytes(sect)
    return head + b"\0" * (0x200 - len(head)) + b"\xc3" + b"\0" * 0x1FF


def ac_selfcheck(ctx, pol):
    """Mint a token and sign the stub: proves the credential, the tools, the service
    and every output check, before a build depends on them. Costs one signature; the
    result is thrown away."""
    if not ac_on(pol):
        raise Refused("Authenticode is off in the signer's policy (ac.enabled)")
    java, jar = check_ac_tools(ctx)
    try:
        with Deadline(ctx, "ac-selfcheck"), Scratch(ctx) as d:
            inp = os.path.join(d, "stub.exe")
            write_file(ctx, inp, stub_pe())
            out = os.path.join(d, "signed.exe")
            shutil.copyfile(inp, out)
            token = ac_token(ctx, pol, d)
            try:
                ac_jsign(ctx, pol, java, jar, token, out, d)
            finally:
                os.unlink(token)
            f = ac_check_output(ctx, pol, inp, out, d)
            sha = sha256_file(out)
    except Refused as e:
        audit(ctx, "selfcheck", "REFUSED-OUTPUT", "ac", "stub", detail=str(e))
        raise
    # It spends a real signature in the publisher's name, so it's on the record too.
    audit(ctx, "selfcheck", "SIGNED", "ac", "stub", sha, tc=f["subject_o"], detail="ac-selfcheck; output discarded")
    return {"ok": True, "subject_o": f["subject_o"], "issuer_cn": f["issuer_cn"], "tsa_cn": f["timestamp"]["tsa_cn"]}


def verb_ac_selfcheck(ctx, args):
    if args:
        raise Usage("ac-selfcheck")
    check_pins(ctx)
    pol = load_policy(ctx)
    check_var(ctx)
    r = ac_selfcheck(ctx, pol)
    print(json.dumps(r, sort_keys=True))
    say("ac-selfcheck ok: a test file signed as O=%s, issued by %s, timestamped by %s" % (r["subject_o"], r["issuer_cn"], r["tsa_cn"]))


# ── admin verbs (root) ─────────────────────────────────────────────────────

def repin(ctx):
    write_pins = compute_pins(ctx)
    path = os.path.join(ctx.etc, "pins.sha256")
    tmp = path + ".tmp"
    with open(tmp, "w") as f:
        f.write(write_pins)
    os.chmod(tmp, 0o644)
    os.rename(tmp, path)
    say("pins.sha256 rewritten:\n" + write_pins.rstrip())


def admin_set_approver(ctx, args):
    if len(args) != 1:
        raise Usage("set-approver <approver.pem>")
    src = args[0]
    if not os.path.isabs(src):
        raise Usage("set-approver needs an absolute path (the wrapper runs from /)")
    data = open(src, "rb").read()
    if len(data) > 4096 or b"-----BEGIN PUBLIC KEY-----" not in data:
        raise Refused("%s is not a PEM public key" % src)
    with Scratch(ctx) as d:
        p = os.path.join(d, "approver.pem")
        write_file(ctx, p, data, 0o644)
        rc, out, err = run([OPENSSL, "ec", "-pubin", "-in", p, "-noout", "-text"])
        if rc != 0 or (b"prime256v1" not in out + err and b"P-256" not in out + err):
            raise Refused("%s is not a P-256 public key" % src)
        dest = os.path.join(ctx.etc, "approver.pem")
        tmp = dest + ".tmp"
        shutil.copyfile(p, tmp)
        os.chmod(tmp, 0o644)
        os.rename(tmp, dest)
    repin(ctx)
    say("approver key installed: sha256 %s" % sha256_file(os.path.join(ctx.etc, "approver.pem")))


def write_etc_file(path, data, mode=0o644):
    """An admin write under etc: a temp file renamed over the old one."""
    tmp = path + ".tmp"
    with open(tmp, "wb") as f:
        f.write(data)
    os.chmod(tmp, mode)
    os.rename(tmp, path)


TSV_HEADER = "# name\tperson\tcheck\tview   (k2sign-admin add-approver / remove-approver; pinned in pins.sha256)\n"


def approver_lines(ctx):
    tsv = os.path.join(approvers_dir(ctx), "approvers.tsv")
    if not os.path.isfile(tsv):
        return []
    return [l for l in open(tsv, encoding="utf-8").read().split("\n") if l.strip() and not l.startswith("#")]


def add_approver_rows(ctx, rows):
    """rows: (name, person, check, view, attest, spki der). Checks names and
    keys against the set, writes the PEMs and approvers.tsv, repins."""
    have = load_approvers(ctx)
    for name, _, _, _, _, der in rows:
        kid = hashlib.sha256(der).hexdigest()
        for a in have:
            if a["name"] == name:
                raise Refused("there is already an approver named %s (remove-approver first)" % name)
            if a["key_id"] == kid:
                raise Refused("this key is already approver %s" % a["name"])
    d = approvers_dir(ctx)
    if not os.path.isdir(d):
        os.mkdir(d, 0o755)
    os.chmod(d, 0o755)
    lines = approver_lines(ctx)
    for name, person, check, view, attest, der in rows:
        write_etc_file(os.path.join(d, name + ".pem"), pem_of_spki(der).encode())
        cols = (name, person, check, view) + ((attest,) if attest != "none" else ())
        lines.append("\t".join(cols))
    write_etc_file(os.path.join(d, "approvers.tsv"), (TSV_HEADER + "\n".join(lines) + "\n").encode("utf-8"))
    repin(ctx)


def admin_add_approver(ctx, args):
    usage = ("add-approver <name> </absolute/key.pem> --person <who> --check biometric|credential "
             "--view device|host|page [--words \"<six words>\"]\n"
             "       add-approver <name> --attest </absolute/enrolment.json> --person <who> [--words \"<six words>\"]\n"
             "       (the phone's enrolment, checked with App Attest: adds <name>-bio and <name>-passcode)")
    opts, pos, i = {}, [], 0
    while i < len(args):
        a = args[i]
        if a in ("--person", "--check", "--view", "--words", "--attest"):
            if i + 1 >= len(args) or a[2:] in opts:
                raise Usage(usage)
            opts[a[2:]] = args[i + 1]
            i += 2
        elif a.startswith("--"):
            raise Usage("add-approver: unknown flag %s\n  %s" % (a, usage))
        else:
            pos.append(a)
            i += 1
    attested = "attest" in opts
    if attested:
        if len(pos) != 1 or "person" not in opts or "check" in opts or "view" in opts:
            raise Usage(usage)
    elif len(pos) != 2 or not {"person", "check", "view"} <= set(opts):
        raise Usage(usage)
    name = pos[0]
    if not APPROVER_NAME_RE.match(name) or name == LEGACY_NAME or (attested and len(name) > 50):
        raise Usage("the name is lowercase letters, digits, '.', '_' and '-' (%s is the Mac's set-approver key)"
                    % LEGACY_NAME)
    person = opts["person"]
    if (not 1 <= len(person.encode("utf-8")) <= 128 or "\t" in person
            or any(sa1_forbidden(ord(c)) for c in person)):
        raise Usage("--person is the name the device shows (1 to 128 bytes, no tabs or hidden characters)")
    check_pins(ctx)
    if attested:
        key_id, cd, att = read_enrol_bundle(opts["attest"])
        challenge, bio, pas = parse_enrol_client_data(cd)
        with Scratch(ctx) as d:
            res = verify_app_attest(ctx, att, cd, key_id, K2_PHONE_APP_ID, ctx.now(), d)
        bio_id = hashlib.sha256(bio).hexdigest()
        if "words" in opts and " ".join(opts["words"].lower().split()) != key_words(bio_id):
            raise Refused("the words you typed (%s) are not the phone's Face ID key's (%s): nothing was added"
                          % (" ".join(opts["words"].split()), key_words(bio_id)))
        with Locked(ctx):
            take_enrol_challenge(ctx, challenge)
        env = res["environment"]
        rows = [(name + "-bio", person, "biometric", "device", env, bio),
                (name + "-passcode", person, "credential", "device", env, pas)]
        add_approver_rows(ctx, rows)
        print("phone enrolment checked with App Attest: %s (verified %s; Apple's leaf ended %s, it is not "
              "checked again)" % (env, iso(res["verified_at"]), iso(res["leaf_not_after"])))
        for n, _, c, v, _, der in rows:
            kid = hashlib.sha256(der).hexdigest()
            print("approver %s added: %s, check %s, view %s, attest %s" % (n, person, c, v, env))
            print("  key id: %s" % kid)
            print("  words:  %s" % key_words(kid))
    else:
        src = pos[1]
        check, view = opts["check"], opts["view"]
        if check not in CHECKS or view not in VIEWS:
            raise Usage("--check is %s; --view is %s" % (" or ".join(CHECKS), ", ".join(VIEWS)))
        if not os.path.isabs(src):
            raise Usage("add-approver needs an absolute path to the key (the wrapper runs from /)")
        data = open(src, "rb").read(4097)
        try:
            if len(data) > 4096:
                raise Refused("too long")
            der = spki_from_pem(data.decode("ascii"))
        except (UnicodeDecodeError, Refused):
            raise Refused("%s is not a P-256 public key (PEM): only P-256 (ES256) keys can approve releases for now"
                          % src)
        kid = hashlib.sha256(der).hexdigest()
        words = key_words(kid)
        if "words" in opts and " ".join(opts["words"].lower().split()) != words:
            raise Refused("the words you typed (%s) are not this key's (%s): this is not the key the device made; "
                          "nothing was added" % (" ".join(opts["words"].split()), words))
        add_approver_rows(ctx, [(name, person, check, view, "none", der)])
        print("approver %s added: %s, check %s, view %s, attest none" % (name, person, check, view))
        print("key id: %s" % kid)
        print("words:  %s" % words)
        if "words" not in opts:
            say("compare the six words with the device's enrol screen; if they differ, remove it now: "
                "sudo /usr/local/libexec/k2sign/k2sign-admin remove-approver %s" % name)
    pol = load_policy(ctx)
    ok = [a["name"] for a in sa1_approvers(ctx, pol)]
    say("releases (require = %s, require_attest = %s): %s%s" % (
        pol["require"], pol["require_attest"],
        ("approved by " + ", ".join(ok)) if ok else "no key approves them yet",
        "" if not ok or meets(LEGACY_CHECK, LEGACY_VIEW, release_require(pol))
        else "; the Mac's K2 Release Approve key no longer can"))


def admin_remove_approver(ctx, args):
    if len(args) != 1:
        raise Usage("remove-approver <name>")
    name = args[0]
    check_pins(ctx)
    found = [a for a in load_approvers(ctx) if a["name"] == name]
    if not found:
        raise Refused("no approver named %s (k2sign-admin list-approvers)" % name)
    d = approvers_dir(ctx)
    lines = [l for l in approver_lines(ctx) if l.split("\t")[0] != name]
    write_etc_file(os.path.join(d, "approvers.tsv"), (TSV_HEADER + "".join(l + "\n" for l in lines)).encode("utf-8"))
    os.unlink(os.path.join(d, name + ".pem"))
    repin(ctx)
    print("approver %s removed (key id %s)" % (name, found[0]["key_id"]))


def admin_list_approvers(ctx, args):
    if args:
        raise Usage("list-approvers")
    check_pins(ctx)
    pol = load_policy(ctx)
    req = release_require(pol)
    print("policy: require = %s; require_attest = %s" % (pol["require"], pol["require_attest"]))
    rows = load_approvers(ctx)
    for a in rows:
        ok = meets(a["check"], a["view"], req) and env_rank(a["attest"]) >= env_rank(pol["require_attest"])
        print("%s\t%s\t%s %s\t%s\t%s\t%s\t%s" % (a["name"], a["person"], a["check"], a["view"], "attest " + a["attest"],
                                                 "approves releases" if ok else "not for releases",
                                                 a["key_id"], key_words(a["key_id"])))
    lp = os.path.join(ctx.etc, "approver.pem")
    if os.path.isfile(lp):
        kid = hashlib.sha256(spki_from_pem(open(lp).read())).hexdigest()
        print("%s\t(the Mac's K2 Release Approve key)\t%s %s\t%s\t%s\t%s" % (
            LEGACY_NAME, LEGACY_CHECK, LEGACY_VIEW,
            "approves releases" if legacy_open(ctx, pol) else "not for releases (a key that meets require is enrolled)",
            kid, key_words(kid)))
    if not rows and not os.path.isfile(lp):
        print("no approvers")


def admin_approve(ctx, args):
    version, base, assets, windows, reapprove, replace = parse_approval_args(args, "approve")
    if replace:
        raise Usage("approve: --replace is a Touch ID approval only (k2sign challenge); break-glass: "
                    "cancel-session, then approve")
    check_pins(ctx)
    pol = load_policy(ctx)
    with Locked(ctx):
        state_dirs(ctx)
        check_new_session(ctx, pol, version, base, assets, windows, reapprove)
        challenge = {"version": version, "base_commit": base, "assets": assets, "windows": windows,
                     "reapproval": reapprove, "max_signatures": len(assets) * 2 + 4, "slots": ["u1", "u2"],
                     "nonce": secrets.token_hex(16)}
        add_ac_to_challenge(pol, challenge)
        sess = write_session(ctx, pol, challenge, "admin")
    print(sess["nonce"])
    say("break-glass session for %s approved by an admin until %s (logged as APPROVED-BY-ADMIN)"
        % (version, hhmm(sess["expires"])))


def admin_generate_u2(ctx, args):
    if args:
        raise Usage("generate-u2")
    check_pins(ctx)
    mkdirs(ctx, ctx.keys)
    key, pw = keyfiles(ctx, "u2")
    if os.path.lexists(key) or os.path.lexists(pw):
        raise Refused("U2 already exists in %s; this runs once (rotation: docs/release/updater-key-ceremony.md)" % ctx.keys)
    password = secrets.token_hex(32)
    with Scratch(ctx) as d:
        pub = os.path.join(d, "u2.pub")
        try:
            # minisign writes the key in root's own scratch; the signer's
            # folder gets it through write_file (no symlink followed, N1).
            tmpkey = os.path.join(d, "u2.key")
            rc, out, err = run([ctx.minisign, "-G", "-p", pub, "-s", tmpkey],
                               input_bytes=("%s\n%s\n" % (password, password)).encode())
            if rc != 0:
                raise Refused("minisign -G failed (%s)" % err.decode(errors="replace").strip()[:200])
            with open(tmpkey, "rb") as f:
                write_file(ctx, key, f.read(), 0o600)
            os.unlink(tmpkey)
            write_file(ctx, pw, password + "\n")
            line = open(pub).read().splitlines()[1].strip()
            key_id = b64_key_id(line)
            # Self-test with the new key against its own public line.
            t = os.path.join(d, "t")
            write_file(ctx, t, "K2 U2 generate self-test\n")
            text = minisign_sign(ctx, "u2", t, "timestamp:%d\tfile:k2-u2-selftest" % ctx.now())
            if minisign_verify(ctx, line, t, text) is None:
                raise Refused("the new U2 key does not verify its own self-test")
        except BaseException:
            for p in (key, pw):
                unlink_var(ctx, p)
            raise
        # A world-readable copy of the PUBLIC line, for the ceremony and for
        # install.sh's check that the tree's U2 is this one.
        gen = os.path.join(ctx.etc, "u2-generated.pub")
        with open(gen + ".tmp", "w") as f:
            f.write(line + "\n")
        os.chmod(gen + ".tmp", 0o644)
        os.rename(gen + ".tmp", gen)
    print(line)
    say("U2 generated inside %s (its password is random and was never shown). Key id %s." % (ctx.keys, key_id))
    say("Public line (safe to share): %s" % line)


def decode_secret_key(raw):
    if not raw.startswith(b"untrusted comment:"):
        try:
            raw = base64.b64decode(b"".join(raw.split()), validate=True)
        except Exception:
            raise Refused("not a minisign or Tauri secret key")
    if not raw.startswith(b"untrusted comment:"):
        raise Refused("not a minisign or Tauri secret key")
    return raw


def admin_import(ctx, args):
    stdin_pw = "--password-stdin" in args
    args = [a for a in args if a != "--password-stdin"]
    if len(args) != 2 or args[0] != "u1":
        raise Usage("import u1 <key file> [--password-stdin]")
    if not os.path.isabs(args[1]):
        raise Usage("import needs an absolute path (the wrapper runs from /)")
    check_pins(ctx)
    pub = pinned_pubkey(ctx, "u1")
    mkdirs(ctx, ctx.keys)
    key, pw = keyfiles(ctx, "u1")
    if os.path.lexists(key) or os.path.lexists(pw):
        raise Refused("U1 is already imported in %s" % ctx.keys)
    raw = decode_secret_key(open(args[1], "rb").read())
    if stdin_pw:
        password = sys.stdin.readline().rstrip("\n")
    else:
        import getpass
        password = getpass.getpass("U1's password (not shown): ")
    if not password:
        raise Refused("empty password")
    try:
        write_file(ctx, key, raw)
        write_file(ctx, pw, password + "\n")
        with Scratch(ctx) as d:
            t = os.path.join(d, "t")
            write_file(ctx, t, "K2 U1 import self-test\n")
            text = minisign_sign(ctx, "u1", t, "timestamp:%d\tfile:k2-u1-import" % ctx.now())
            algo, key_id = sig_algo(text)
            if key_id != b64_key_id(pub) or minisign_verify(ctx, pub, t, text) is None:
                raise Refused("the imported key and password don't make a signature the pinned U1 key %s verifies"
                              % b64_key_id(pub))
    except BaseException:
        for p in (key, pw):
            unlink_var(ctx, p)
        raise
    say("U1 imported into %s; it signs and verifies with the pinned key %s." % (ctx.keys, b64_key_id(pub)))


# ── pool images: the sign-image mode (pool PRD §7.2, T12) ──────────────────
#
# A mode of its own, with its own policy switch (image_signing) and its own
# keys: it signs the pool's guest image manifest (crates/k2-node
# admin/vmimage.rs, root's step-8c check) with ECDSA P-256, through the
# pinned /usr/bin/openssl (LibreSSL). Nothing above this line changes for it.
#   image-challenge      (the unsigned manifest on stdin) -> a K2-SIGNED-APPROVAL-1
#                        payload of kind k2.pool-image: the owner's card (the version,
#                        the command line, each file's size and sha256, the key)
#   sign-image <nonce>   (that card's signed-approval record on stdin) -> manifest.json
#   admin: generate-image-key <kid>    remove-image-key <kid>
# The private keys are var/image-keys/<kid>.pem (0600, the signing user's).
# Only image_key_path names that folder, and only the functions below call
# it: no other mode can load an image key (tests/release/k2sign-image.sh
# reads this file and checks). An image key signs in one place, image_sign,
# and only image_signed_bytes, which always starts with IMAGE_DOMAIN and a
# zero byte, as root's check expects. The public halves are etc/image-keys
# (pinned in pins.sha256), at most two, as root's [[microvm.image_keys]].

IMAGE_DOMAIN = b"k2-pool-image-v1"
# Root's own values (vmimage.rs; the test compares them when it is in the tree).
IMAGE_CMDLINE = "console=none reboot=k panic=-1 pci=off init=/sbin/k5-guest-init"
IMAGE_KERNEL_MAX = 256 << 20
IMAGE_DISK_MAX = 256 << 30
IMAGE_MANIFEST_MAX = 16 * 1024
IMAGE_FILES = (("kernel", IMAGE_KERNEL_MAX), ("rootfs", IMAGE_DISK_MAX), ("toolchain", IMAGE_DISK_MAX))
IMAGE_FIELDS = ("ver", "cmdline", "kernel", "rootfs", "toolchain", "kid")
IMAGE_KEYS_MAX = 2
IMAGE_KEYS = "image-keys"  # etc/image-keys: "<kid> <base64 SPKI DER>" lines
IMAGE_KEY_DIR = "image-keys"  # var/image-keys/<kid>.pem
IMAGE_KIND = "k2.pool-image"
# Root's kid (1-32 of a-z 0-9 -), not starting with "-".
IMAGE_KID_RE = re.compile(r"[a-z0-9][a-z0-9-]{0,31}")
# The versions k2sign signs: YYYY.MM.DD-N, a subset of root's valid_image_ver,
# so "above the last one" has one meaning.
IMAGE_VER_RE = re.compile(r"([0-9]{4})\.([0-9]{2})\.([0-9]{2})-([1-9][0-9]{0,3})")
# A version dated after tomorrow (UTC) is refused: the last one signed only
# goes up, so a far-off date would block every image after it.
IMAGE_AHEAD_SECS = 86400


def image_on(pol):
    if pol["image_signing"] != "on":
        raise Refused("image signing is off in the policy (image_signing = off)")


def image_ver(v):
    """((y, m, d, n), that day's epoch) of an image version; refused otherwise."""
    m = IMAGE_VER_RE.fullmatch(v) if isinstance(v, str) else None
    if not m:
        raise Refused("image version %r: k2sign signs YYYY.MM.DD-N (N from 1 to 9999)" % (v,))
    y, mo, d, n = (int(x) for x in m.groups())
    try:
        t = time.strptime("%04d.%02d.%02d" % (y, mo, d), "%Y.%m.%d")
    except ValueError:
        t = None
    if t is None or not 2000 <= y <= 9999:
        raise Refused("image version %r: not a real date" % v)
    return (y, mo, d, n), calendar.timegm(t)


def image_kid(kid):
    if not isinstance(kid, str) or not IMAGE_KID_RE.fullmatch(kid):
        raise Refused("image key id %r: 1 to 32 of a-z 0-9 -, not starting with -" % (kid,))
    return kid


def image_key_path(ctx, kid):
    """The one name of an image key's private file."""
    return os.path.join(ctx.var, IMAGE_KEY_DIR, image_kid(kid) + ".pem")


def image_key_ready(ctx, kid):
    """The key's file is in place (a 0700 folder, a 0600 plain file); not read."""
    path = image_key_path(ctx, kid)
    d = os.path.dirname(path)
    if os.path.islink(d) or not os.path.isdir(d) or mode_of(d) != 0o700:
        raise Refused("%s must be a folder with mode 700 (k2sign-admin generate-image-key)" % d)
    if os.path.islink(path) or not os.path.isfile(path):
        raise Refused("image key %s is not installed here (k2sign-admin generate-image-key %s)" % (kid, kid))
    if mode_of(path) != 0o600:
        raise Refused("%s must be mode 600" % path)
    return path


def load_image_pubkeys(ctx):
    """{kid: SPKI DER} from etc/image-keys (pinned); {} when there is none."""
    p = os.path.join(ctx.etc, IMAGE_KEYS)
    if not os.path.isfile(p):
        return {}
    keys = {}
    for raw in open(p).read().splitlines():
        line = raw.split("#", 1)[0].strip()
        if not line:
            continue
        parts = line.split()
        if len(parts) != 2 or not IMAGE_KID_RE.fullmatch(parts[0]) or parts[0] in keys:
            raise Refused("image-keys: bad line %r" % raw)
        try:
            der = base64.b64decode(parts[1], validate=True)
        except Exception:
            raise Refused("image-keys: %s is not base64" % parts[0])
        keys[parts[0]] = p256_spki(der)
    if len(keys) > IMAGE_KEYS_MAX or len(set(keys.values())) != len(keys):
        raise Refused("image-keys: at most %d keys, each a different key" % IMAGE_KEYS_MAX)
    return keys


def image_manifest(raw):
    """The unsigned manifest: strict JSON with root's fields but sig (k2sign
    adds it), each in root's bounds, and root's command line."""
    if len(raw) > IMAGE_MANIFEST_MAX:
        raise Refused("the image manifest is over %d bytes" % IMAGE_MANIFEST_MAX)
    m = web_json(raw, "the image manifest")
    if not isinstance(m, dict) or set(m) != set(IMAGE_FIELDS):
        raise Refused("the image manifest holds exactly %s (no sig: k2sign adds it), not %s"
                      % (", ".join(IMAGE_FIELDS), ", ".join(sorted(m)) if isinstance(m, dict) else "that"))
    image_ver(m["ver"])
    if m["cmdline"] != IMAGE_CMDLINE:
        raise Refused("the image manifest's cmdline %r is not root's GUEST_CMDLINE %r" % (m["cmdline"], IMAGE_CMDLINE))
    for f, mx in IMAGE_FILES:
        x = m[f]
        if not isinstance(x, dict) or set(x) != {"size", "sha256"}:
            raise Refused("the image manifest's %s holds exactly size and sha256" % f)
        s = x["size"]
        if not isinstance(s, int) or isinstance(s, bool) or not 1 <= s <= mx:
            raise Refused("the image manifest's %s size must be 1 to %d bytes, not %r" % (f, mx, s))
        if not isinstance(x["sha256"], str) or not HEX64_RE.fullmatch(x["sha256"]):
            raise Refused("the image manifest's %s sha256 must be 64 lowercase hex" % f)
    image_kid(m["kid"])
    return m


def image_parts(m):
    """vmimage.rs ImageManifest::signed_parts: every field but sig, in order."""
    p = [m["ver"].encode(), m["cmdline"].encode()]
    for f, _ in IMAGE_FILES:
        p += [str(m[f]["size"]).encode(), m[f]["sha256"].encode()]
    p.append(m["kid"].encode())
    return p


def image_signed_bytes(m):
    """What an image key signs, and all it ever signs: k2-node-proto's
    signed_bytes(IMAGE_DOMAIN, image_parts(m)), that is the domain, a zero
    byte, then each part as a u32 big-endian length and its bytes."""
    out = IMAGE_DOMAIN + b"\0"
    for x in image_parts(m):
        out += struct.pack(">I", len(x)) + x
    return out


def image_last(ctx):
    """The last image signed ({ver, kid, sha256, signed}), or None."""
    path = os.path.join(ctx.state, "image", "last.json")
    raw = read_var(ctx, path)
    if raw is None:
        return None
    try:
        rec = json.loads(raw.decode())
    except ValueError:
        rec = None
    if not isinstance(rec, dict) or not isinstance(rec.get("ver"), str) or not IMAGE_VER_RE.fullmatch(rec["ver"]):
        raise Refused("state/image/last.json is corrupt")
    return rec


def image_check_new(ctx, m):
    """Above the last one signed, not dated ahead, its key pinned and in
    place. Returns (the last record or None, the key's SPKI DER)."""
    order, day = image_ver(m["ver"])
    if day > ctx.now() + IMAGE_AHEAD_SECS:
        raise Refused("image version %s is dated after tomorrow (UTC)" % m["ver"])
    last = image_last(ctx)
    if last is not None and order <= image_ver(last["ver"])[0]:
        raise Refused("image version %s is not above %s, the last one signed: an image version is never "
                      "reused or rolled back" % (m["ver"], last["ver"]))
    keys = load_image_pubkeys(ctx)
    if m["kid"] not in keys:
        raise Refused("image key %s is not pinned here (etc/%s; k2sign-admin generate-image-key)" % (m["kid"], IMAGE_KEYS))
    image_key_ready(ctx, m["kid"])
    return last, keys[m["kid"]]


def image_card(m):
    """The fields the owner's card shows, all the signature covers."""
    c = [("image_version", m["ver"]), ("cmdline", m["cmdline"])]
    for f, _ in IMAGE_FILES:
        c += [(f + "_size", m[f]["size"]), (f + "_sha256", m[f]["sha256"])]
    c.append(("image_key", m["kid"]))
    return c


def image_payload(ctx, pol, keys, m, last, nonce, now):
    persons = sorted({a["person"] for a in keys})
    if len(persons) != 1:
        raise Refused("the approver keys that meet require (%s) belong to %s: one person approves an image"
                      % (pol["require"], ", ".join(persons)))
    body = dict(image_card(m))
    body["previous_version"] = last["ver"] if last is not None else ""
    obj = {
        "kind": IMAGE_KIND, "kind_v": 1, "rp": rp_name(), "approver": persons[0],
        "approver_keys": [a["key_id"] for a in keys], "nonce": nonce,
        "issued": iso(now), "answer_by": iso(now + int(pol["challenge_minutes"]) * 60), "body": body,
    }
    payload = SA1_PREFIX + json.dumps(obj, separators=(",", ":"), ensure_ascii=False).encode("utf-8")
    sa1_parse_payload(payload)  # never issue bytes a device would refuse
    return payload


def image_audit(ctx, event, m, sha="", detail=""):
    path = os.path.join(ctx.audit_dir, "images", "signatures.tsv")
    clean = lambda s: str(s).replace("\t", "\\t").replace("\n", " ")
    line = "\t".join(clean(x) for x in (iso(ctx.now()), event, m.get("ver", ""), m.get("kid", ""), sha, detail)) + "\n"
    append_text(ctx, path, line, header="time\tevent\timage_version\timage_key\tsha256\tdetail")


def image_read_stdin(ctx, path, limit, what):
    try:
        n = read_stdin_to(ctx, path, limit)
    except Refused:
        raise Refused("%s is over %d bytes" % (what, limit))
    if n == 0:
        raise Refused("no %s on stdin" % what)
    return open(path, "rb").read()


def image_sign(ctx, m, spki_der, d):
    """The one place an image key signs: image_signed_bytes(m), with the
    pinned openssl, then checked against the key's pinned public half.
    Returns the base64 DER signature root's manifest carries."""
    key = image_key_ready(ctx, m["kid"])
    msg, sig, pub = (os.path.join(d, n) for n in ("image.msg", "image.sig", "image.pub.pem"))
    write_file(ctx, msg, image_signed_bytes(m))
    rc, out, err = run([OPENSSL, "dgst", "-sha256", "-sign", key, "-out", sig, msg])
    if rc != 0:
        raise Refused("openssl could not sign with image key %s (%s)" % (m["kid"], first_line(err)))
    der = open(sig, "rb").read()
    write_file(ctx, pub, pem_of_spki(spki_der))
    rc, out, err = run([OPENSSL, "dgst", "-sha256", "-verify", pub, "-signature", sig, msg])
    if not (rc == 0 and out.strip() == b"Verified OK"):
        raise Refused("the signature does not verify with image key %s's pinned public key: nothing was signed" % m["kid"])
    return base64.b64encode(der).decode()


def verb_image_challenge(ctx, args):
    if args:
        raise Usage("image-challenge   (the unsigned image manifest on stdin)")
    check_pins(ctx)
    pol = load_policy(ctx)
    image_on(pol)
    keys = sa1_approvers(ctx, pol)
    if not keys:
        raise Refused("no enrolled approver key meets the policy (require = %s, require_attest = %s): enrol one "
                      "with k2sign-admin add-approver" % (pol["require"], pol["require_attest"]))
    with Locked(ctx), Scratch(ctx) as d:
        raw = image_read_stdin(ctx, os.path.join(d, "in"), IMAGE_MANIFEST_MAX, "image manifest")
        m = image_manifest(raw)
        last, _ = image_check_new(ctx, m)
        now = ctx.now()
        nonce = secrets.token_hex(16)
        payload = image_payload(ctx, pol, keys, m, last, nonce, now)
        cdir = os.path.join(ctx.state, "image", "challenges")
        mkdirs(ctx, cdir)
        rec = {"payload_b64": base64.b64encode(payload).decode(), "manifest_b64": base64.b64encode(raw).decode(),
               "issued": now, "used": False}
        write_file(ctx, os.path.join(cdir, nonce + ".json"), json.dumps(rec, sort_keys=True))
    sys.stdout.flush()
    sys.stdout.buffer.write(payload)


def verb_sign_image(ctx, args):
    if len(args) != 1 or not NONCE_RE.fullmatch(args[0]):
        raise Usage("sign-image <nonce>   (on stdin: the signed-approval record for that image-challenge)")
    nonce = args[0]
    check_pins(ctx)
    pol = load_policy(ctx)
    image_on(pol)
    with Locked(ctx), Scratch(ctx) as d:
        cpath = os.path.join(ctx.state, "image", "challenges", nonce + ".json")
        raw = read_var(ctx, cpath)
        if raw is None:
            raise Refused("unknown image challenge %s" % nonce)
        rec = json.loads(raw.decode())
        if rec["used"]:
            raise Refused("image challenge already used")
        if ctx.now() > rec["issued"] + int(pol["challenge_minutes"]) * 60:
            raise Refused("image challenge expired")
        stored = base64.b64decode(rec["payload_b64"])
        m = image_manifest(base64.b64decode(rec["manifest_b64"]))
        try:
            r = sa1_parse_record(image_read_stdin(ctx, os.path.join(d, "record.json"), SA1_RECORD_MAX,
                                                  "approval record"))
            req = release_require(pol)
            need = {"rp": rp_name(), "kind": IMAGE_KIND, "check": req[0], "view": req[1],
                    "attest": pol["require_attest"], "now": ctx.now(), "nonce": nonce}
            p, k = sa1_check(ctx, load_approvers(ctx), r, stored, need, d)
            body = dict(p["body"])
            if any(body.get(f) != v for f, v in image_card(m)):
                raise Sa1Refused("payload_mismatch", "the card is not this manifest's")
        except Refused as e:
            image_audit(ctx, "REFUSED-IMAGE-APPROVAL", m, detail="%s; nonce %s" % (e, nonce))
            raise
        rec["used"] = True
        write_file(ctx, cpath, json.dumps(rec, sort_keys=True))
        # The world may have moved since the card was issued.
        last, spki = image_check_new(ctx, m)
        out = {f: m[f] for f in IMAGE_FIELDS}
        out["sig"] = image_sign(ctx, m, spki, d)
        text = json.dumps(out, indent=1) + "\n"
        sha = hashlib.sha256(text.encode()).hexdigest()
        write_file(ctx, os.path.join(ctx.state, "image", "last.json"), json.dumps(
            {"ver": m["ver"], "kid": m["kid"], "sha256": sha, "signed": iso(ctx.now())}, sort_keys=True))
        image_audit(ctx, "SIGNED-IMAGE", m, sha, "approved by %s:%s:%s; nonce %s" % (k["name"], k["check"], k["view"], nonce))
    sys.stdout.write(text)
    say("image %s signed with image key %s (approved by %s)" % (m["ver"], m["kid"], k["name"]))


def image_keys_text(keys):
    return ("# K2 pool image keys (k2sign-admin generate-image-key / remove-image-key). Root-owned,\n"
            "# in pins.sha256. <kid> <base64 SPKI DER>; the private halves are /var/k2sign/image-keys.\n"
            + "".join("%s %s\n" % (kid, base64.b64encode(der).decode()) for kid, der in keys.items()))


def admin_write_image_keys(ctx, keys):
    path = os.path.join(ctx.etc, IMAGE_KEYS)
    if keys:
        write_etc_file(path, image_keys_text(keys).encode())
    elif os.path.lexists(path):
        os.unlink(path)
    repin(ctx)


def admin_generate_image_key(ctx, args):
    if len(args) != 1:
        raise Usage("generate-image-key <kid>   (the kid root's [[microvm.image_keys]] names: 1-32 of a-z 0-9 -)")
    kid = args[0]
    path = image_key_path(ctx, kid)
    check_pins(ctx)
    keys = load_image_pubkeys(ctx)
    if kid in keys or os.path.lexists(path):
        raise Refused("image key %s already exists (remove-image-key %s first)" % (kid, kid))
    if len(keys) >= IMAGE_KEYS_MAX:
        raise Refused("there are already %d image keys, the most root pins (remove-image-key one first)" % IMAGE_KEYS_MAX)
    mkdirs(ctx, os.path.dirname(path))
    with Scratch(ctx) as d:
        # openssl writes the key in root's own scratch; the signer's folder
        # gets it through write_file (no symlink followed). No signature is
        # made here: an image key signs only in sign-image.
        tmpkey, pubder = os.path.join(d, "k.pem"), os.path.join(d, "pub.der")
        rc, out, err = run([OPENSSL, "ecparam", "-name", "prime256v1", "-genkey", "-noout", "-out", tmpkey])
        if rc != 0:
            raise Refused("openssl ecparam -genkey failed (%s)" % first_line(err))
        rc, out, err = run([OPENSSL, "ec", "-in", tmpkey, "-pubout", "-outform", "DER", "-out", pubder])
        if rc != 0:
            raise Refused("openssl ec -pubout failed (%s)" % first_line(err))
        der = p256_spki(open(pubder, "rb").read())
        with open(tmpkey, "rb") as f:
            secret = f.read()
        os.unlink(tmpkey)
        old = dict(keys)
        try:
            write_file(ctx, path, secret, 0o600)
            if read_var(ctx, path) != secret:
                raise Refused("the image key did not land intact in %s" % path)
            keys[kid] = der
            admin_write_image_keys(ctx, keys)
        except BaseException:
            unlink_var(ctx, path)
            try:
                admin_write_image_keys(ctx, old)
            except Exception:
                pass
            raise
    pem = pem_of_spki(der)
    print(pem, end="")
    say("image key %s made inside %s; its public half is pinned in etc/%s." % (kid, os.path.dirname(path), IMAGE_KEYS))
    say("For root's jobs.toml:\n[[microvm.image_keys]]\nkid = \"%s\"\npublic_key = \"\"\"\n%s\"\"\"" % (kid, pem))


def admin_remove_image_key(ctx, args):
    if len(args) != 1:
        raise Usage("remove-image-key <kid>")
    kid = args[0]
    path = image_key_path(ctx, kid)
    check_pins(ctx)
    keys = load_image_pubkeys(ctx)
    if kid not in keys and not os.path.lexists(path):
        raise Refused("there is no image key %s" % kid)
    unlink_var(ctx, path)
    keys.pop(kid, None)
    admin_write_image_keys(ctx, keys)
    say("image key %s removed (its private file and its pin). Take it out of root's [[microvm.image_keys]] too." % kid)


SIGNER_VERBS = {"preflight": verb_preflight, "challenge": verb_challenge, "approve": verb_approve,
                "sign": verb_sign, "check": verb_check, "status": verb_status, "gh-selfcheck": verb_gh_selfcheck, "keys": verb_keys,
                "compute-evidence": verb_compute_evidence, "compute-pins": verb_compute_pins,
                "compute-rehearse": verb_compute_rehearse,
                "ac": verb_ac, "ac-selfcheck": verb_ac_selfcheck,
                "image-challenge": verb_image_challenge, "sign-image": verb_sign_image}
def admin_set_gh_token(ctx, args):
    if args not in ([], ["--stdin"]):
        raise Usage("set-gh-token [--stdin]   (a fine-grained, read-only token for the repo)")
    check_pins(ctx)
    if args:
        token = sys.stdin.readline().strip()
    else:
        import getpass
        token = getpass.getpass("GitHub token (not shown): ").strip()
    if not TOKEN_RE.match(token):
        raise Refused("that doesn't look like a GitHub token")
    d = os.path.join(ctx.var, "gh")
    mkdirs(ctx, d)
    write_file(ctx, os.path.join(d, "token"), token + "\n")
    pol = load_policy(ctx)
    gh_api(ctx, pol, "/repos/%s" % pol["repo"])
    say("GitHub token saved for %s; it reads %s." % (SIGNER_USER, pol["repo"]))


def admin_repin(ctx, args):
    if args:
        raise Usage("repin")
    repin(ctx)


def write_compute_pins(ctx, controller, nodes):
    lines = ["# K2 Compute pins (prd-signing-user-v1 S3b), written by k2sign-admin. Root-owned, in pins.sha256.",
             "# The signer accepts a compute build only from a job this controller sent to these nodes."]
    if controller:
        lines.append("controller %s" % controller)
    for fp, (name, der) in sorted(nodes.items(), key=lambda kv: kv[1][0]):
        lines.append("node %s %s %s" % (name, fp, base64.b64encode(der).decode()))
    dest = os.path.join(ctx.etc, COMPUTE_PINS)
    tmp = dest + ".tmp"
    with open(tmp, "w") as f:
        f.write("\n".join(lines) + "\n")
    os.chmod(tmp, 0o644)
    os.rename(tmp, dest)
    repin(ctx)


def controller_fp_of_key(ctx, path):
    """sha256 of the SubjectPublicKeyInfo of the controller's key file (K2's
    ~/.k2/tunnel-key.pem: k2-core compute::controller_key, fingerprint =
    sha256 of the SPKI DER). Root reads it without following a link, hands
    it to openssl on stdin (never copied to disk) and keeps only the public
    half's hash."""
    try:
        fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
    except OSError as e:
        raise Refused("can't read the controller key %s (%s)" % (path, e.strerror))
    try:
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            raise Refused("the controller key %s is not a regular file" % path)
        with os.fdopen(fd, "rb") as f:
            fd = None
            pem = f.read(16385)
    finally:
        if fd is not None:
            os.close(fd)
    if len(pem) > 16384 or b"PRIVATE KEY-----" not in pem:
        raise Refused("%s is not a PEM private key (K2's ~/.k2/tunnel-key.pem)" % path)
    rc, out, err = run([OPENSSL, "pkey", "-pubout", "-outform", "DER"], input_bytes=pem)
    if rc != 0:
        raise Refused("openssl can't read the controller key %s (%s)" % (path, err.decode(errors="replace").strip()[:200]))
    try:
        der = p256_spki(out)
    except Refused:
        raise Refused("the controller key %s is not a P-256 key" % path)
    return hashlib.sha256(der).hexdigest()


def admin_pin_compute_controller(ctx, args):
    """This Mac's K2 controller key fingerprint (the controller_fp every
    receipt names; each node's run/status.json shows it as controller_fp).
    Pinned only when the fingerprint a person typed (read on a node's own
    console) is the one root derives from the controller's key on this Mac
    (S3b review: the pin must prove what it says)."""
    if len(args) != 2 or not FP_RE.match(args[0]):
        raise Usage("pin-compute-controller <fingerprint: 64 lowercase hex, controller_fp read on a node> "
                    "<the controller's key: /Users/<release user>/.k2/tunnel-key.pem>")
    if not os.path.isabs(args[1]):
        raise Usage("pin-compute-controller needs an absolute key path (the wrapper runs from /)")
    check_pins(ctx)
    fp = controller_fp_of_key(ctx, args[1])
    if fp != args[0]:
        raise Refused("the controller key %s has fingerprint %s, not the %s you typed: not pinned" % (args[1], fp, args[0]))
    _, nodes = load_compute_pins(ctx)
    write_compute_pins(ctx, args[0], nodes)
    say("compute controller pinned: %s (it equals the fingerprint of %s)" % (args[0], args[1]))


def admin_pin_compute_node(ctx, args):
    """A release node's public key, pinned only when its fingerprint equals
    the one a person typed after reading it out of band: node_fp in that
    node's own run/status.json, read on the node's console or from another
    machine, never through this Mac's K2 (S3b review M2)."""
    if len(args) != 3 or not NODE_NAME_RE.match(args[0]):
        raise Usage("pin-compute-node <node name> <public key pem file> <expected fingerprint: 64 hex, from the node itself>")
    if not FP_RE.match(args[2]):
        raise Usage("the expected fingerprint is 64 lowercase hex (node_fp in the node's run/status.json)")
    if not os.path.isabs(args[1]):
        raise Usage("pin-compute-node needs an absolute path (the wrapper runs from /)")
    check_pins(ctx)
    with open(args[1]) as f:
        der = spki_from_pem(f.read(8192))
    fp = hashlib.sha256(der).hexdigest()
    if fp != args[2]:
        raise Refused("that key's fingerprint is %s, not the %s you read from node %s: not pinned" % (fp, args[2], args[0]))
    controller, nodes = load_compute_pins(ctx)
    for other_fp, (n, _) in list(nodes.items()):
        if n == args[0]:
            del nodes[other_fp]
        elif other_fp == fp:
            raise Refused("that key is already pinned as node %s" % n)
    nodes[fp] = (args[0], der)
    write_compute_pins(ctx, controller, nodes)
    say("compute node %s pinned: fingerprint %s (it equals the one you read from the node)" % (args[0], fp))


def admin_unpin_compute_node(ctx, args):
    if len(args) != 1 or not NODE_NAME_RE.match(args[0]):
        raise Usage("unpin-compute-node <node name>")
    check_pins(ctx)
    controller, nodes = load_compute_pins(ctx)
    left = {fp: v for fp, v in nodes.items() if v[0] != args[0]}
    if len(left) == len(nodes):
        raise Refused("no compute node %s is pinned" % args[0])
    write_compute_pins(ctx, controller, left)
    say("compute node %s unpinned" % args[0])


def admin_clear_compute_evidence(ctx, args):
    """Drop a version's registered compute evidence, so its x86 daemon goes
    the GitHub way again (the documented fallback). Audited. The replay
    registry stays, and the one-sha-per-asset rule still holds: bytes
    already signed for this version stay the only ones it signs."""
    if len(args) != 1:
        raise Usage("clear-compute-evidence <version>")
    version = check_version(args[0])
    check_pins(ctx)
    with Locked(ctx):
        p = compute_state_path(ctx, version)
        if not os.path.exists(p):
            raise Refused("%s has no compute evidence registered" % version)
        if os.path.islink(p):
            raise Refused("%s is a symlink: refused" % p)
        summary = read_json(p).get("summary") or {}
        # Audit first, then remove (unlinkat: never a symlink's target, N1).
        audit(ctx, version, "COMPUTE-EVIDENCE-CLEARED-BY-ADMIN", detail="tree %s; %s" % (summary.get("tree"), "; ".join(
            "%s job %s" % (k, (v or {}).get("job")) for k, v in sorted((summary.get("jobs") or {}).items()))))
        unlink_var(ctx, p)
    say("compute evidence for %s cleared (audited): its x86 daemon now needs GitHub's attestation" % version)


def read_var(ctx, path):
    """The bytes of a file under /var/k2sign, or None when it is missing;
    never through a symlink or a hard link (admin reads as root)."""
    folder, name = var_split(ctx, path)
    dfd = var_dirfd(ctx, folder, create=False)
    if dfd is None:
        return None
    try:
        try:
            fd = os.open(name, os.O_RDONLY | FILE_FLAGS, dir_fd=dfd)
        except FileNotFoundError:
            return None
        except OSError as e:
            raise Refused("%s: %s (a symlink is refused)" % (path, e.strerror))
    finally:
        os.close(dfd)
    try:
        check_opened(ctx, fd, path)
        chunks = []
        while True:
            b = os.read(fd, 1 << 16)
            if not b:
                break
            chunks.append(b)
        return b"".join(chunks)
    finally:
        os.close(fd)


def rename_var(ctx, path, new_name):
    """Rename a file under /var/k2sign within its folder (renameat: a
    symlink is moved, never its target); never replaces anything."""
    folder, name = var_split(ctx, path)
    if "/" in new_name or new_name in (".", ".."):
        raise Refused("internal: bad new name %r" % new_name)
    dfd = var_dirfd(ctx, folder, create=False)
    if dfd is None:
        raise Refused("%s: its folder is missing" % path)
    try:
        try:
            os.stat(new_name, dir_fd=dfd, follow_symlinks=False)
        except FileNotFoundError:
            pass
        else:
            raise Refused("%s/%s already exists: refused" % (os.path.dirname(path), new_name))
        os.rename(name, new_name, src_dir_fd=dfd, dst_dir_fd=dfd)
    finally:
        os.close(dfd)


def link_var(ctx, path, new_name):
    """A second name for a plain file under /var/k2sign, in its folder
    (linkat, never following a symlink); never replaces anything."""
    folder, name = var_split(ctx, path)
    if "/" in new_name or new_name in (".", ".."):
        raise Refused("internal: bad new name %r" % new_name)
    if read_var(ctx, path) is None:
        raise Refused("%s is missing" % path)
    dfd = var_dirfd(ctx, folder, create=False)
    try:
        try:
            os.link(name, new_name, src_dir_fd=dfd, dst_dir_fd=dfd, follow_symlinks=False)
        except FileExistsError:
            raise Refused("%s/%s already exists: refused" % (os.path.dirname(path), new_name))
    finally:
        os.close(dfd)


def unused_problems(ctx, version, sess):
    """Why <version>'s approval counts as used (never replaced): release
    signatures (audit log, asset registry, the session's count) or
    registered compute evidence. Empty: nothing."""
    found = release_signatures(ctx, version)
    if sess is not None and (int(sess.get("count", 0)) != 0 or sess.get("signed")):
        found.append("session: %s signature(s)" % sess.get("count"))
    if read_var(ctx, compute_state_path(ctx, version)) is not None:
        found.append("K2 Compute evidence registered")
    return found


def release_signatures(ctx, version):
    """Every signature of a release file under <version>, from the audit log
    and the one-sha-per-asset registry. The preflight self-test is not one
    (it signs a fixed text, never a release file). A SIGNED line before the
    version's last RELEASE-RESET-UNPUBLISHED-BY-ADMIN line is a signature of
    a run that was never published and was reset (reset-unpublished): it
    stays in the log and no longer counts; the lines after it count."""
    found = []
    text = read_var(ctx, os.path.join(ctx.audit_dir, version, "signatures.tsv"))
    for line in (text or b"").decode().splitlines():
        f = line.split("\t")
        if f[:2] == ["time", "event"]:
            continue  # the header
        if len(f) < 4:
            raise Refused("audit/%s/signatures.tsv has a malformed line: %r" % (version, line[:120]))
        if f[1] == RESET_UNPUBLISHED_EVENT:
            found = []
        elif f[1] == "SIGNED" and f[3] != SELF_TEST_ASSET:
            found.append("audit: %s %s %s" % (f[0], f[2], f[3]))
    reg = read_var(ctx, os.path.join(ctx.state, "assets", version + ".tsv"))
    for line in (reg or b"").decode().splitlines():
        if line.strip():
            found.append("registry: %s" % line.split("\t")[0])
    return found


def admin_cancel_session(ctx, args):
    """Break-glass (the normal path is a Touch ID replacement: challenge
    --replace, which release.sh asks for itself). Cancel a version's approval
    session that signed NOTHING: a release run that stopped before any build
    (a failed gate, 0.46.11) and must re-run on another base commit, when
    the Touch ID path can't be used. The session file is kept, moved aside to
    sessions/<version>.json.cancelled-<UTC time>, and state/last_version
    goes back to what it was before this version's first approval, so a
    fresh challenge for the same version works. Both are audited.

    Refused once anything was signed under the version, published or not:
    the audit log, the asset registry and the session's count must hold no
    release signature. Refused too with compute evidence registered.

    A session written before prev_last_version was recorded needs
    --restore-last-version <lower x.y.z> (the admin names it; never
    guessed). With no session file left (one moved aside by hand), the
    same flag only puts last_version back, after the same checks."""
    usage = "cancel-session <version> [--restore-last-version <x.y.z>]"
    restore_arg = None
    rest = []
    it = iter(args)
    for a in it:
        if a == "--restore-last-version":
            restore_arg = next(it, None)
            if restore_arg is None:
                raise Usage(usage)
            check_version(restore_arg)
        elif a.startswith("--"):
            raise Usage("cancel-session: unknown flag %s" % a)
        else:
            rest.append(a)
    if len(rest) != 1:
        raise Usage(usage)
    version = check_version(rest[0])
    if restore_arg is not None and vtuple(restore_arg) >= vtuple(version):
        raise Refused("--restore-last-version %s must be lower than %s" % (restore_arg, version))
    check_pins(ctx)
    aside = None
    with Locked(ctx):
        state_dirs(ctx)
        spath = session_path(ctx, version)
        raw = read_var(ctx, spath)
        sess = json.loads(raw.decode()) if raw is not None else None
        if sess is None and restore_arg is None:
            raise Refused("%s has no approval session to cancel" % version)
        if sess is not None and sess.get("version") != version:
            raise Refused("%s holds a session for %r: refused" % (spath, sess.get("version")))
        signed = release_signatures(ctx, version)
        if sess is not None and (int(sess.get("count", 0)) != 0 or sess.get("signed")):
            signed.append("session: %s signature(s)" % sess.get("count"))
        if signed:
            raise Refused("%s has signatures (%s): a session that signed anything is never cancelled; "
                          "investigate (the release may be out) and release a new version instead"
                          % (version, "; ".join(signed[:6]) + ("; ..." if len(signed) > 6 else "")))
        if read_var(ctx, compute_state_path(ctx, version)) is not None:
            raise Refused("%s has K2 Compute evidence registered (release.sh Step 10.5 ran): investigate; "
                          "clear-compute-evidence first only if you are sure nothing was signed or published" % version)
        last = last_version(ctx)
        # A version on a maintenance release line (older than the newest): what
        # goes back is that line's last version (lines.json), from the
        # session's prev_line_last; state/last_version is the newest line's
        # and stays.
        line = version_line(version)
        lines = load_lines(ctx)
        on_line = (last is not None and version_line(last) != line
                   and (lines.get(line) or {}).get("maintenance") is not None)
        if on_line:
            last = (lines.get(line) or {}).get("last")
        key = "prev_line_last" if on_line else "prev_last_version"
        what = ("release line %s's last version" % line) if on_line else "state/last_version"
        # What last_version goes back to: the session's record, else the admin's.
        restore = None
        if last == version:
            if sess is not None and key in sess:
                restore = (sess[key], "recorded in the session")
                if restore_arg is not None and restore_arg != restore[0]:
                    raise Refused("the session records %s %s before %s's approval, not %s: "
                                  "drop --restore-last-version" % (what if on_line else "last_version", restore[0],
                                                                   version, restore_arg))
                if restore[0] is not None and (not VERSION_RE.match(str(restore[0]))
                                               or vtuple(restore[0]) >= vtuple(version)):
                    raise Refused("the session's %s %r is not a version below %s" % (key, restore[0], version))
            elif restore_arg is not None:
                restore = (restore_arg, "named by the admin")
            else:
                raise Refused("%s's session has no %s (written before it was recorded) and "
                              "%s is %s: name the version before it (the last one released) "
                              "with --restore-last-version <x.y.z>" % (version, key, what, last))
            if on_line and restore[0] is not None and version_line(restore[0]) != line:
                raise Refused("%s %s is not on release line %s" % (key, restore[0], line))
        elif restore_arg is not None:
            raise Refused("%s is %s, not %s: nothing to restore; drop --restore-last-version"
                          % (what, last, version))
        if sess is not None:
            aside = "%s.json.cancelled-%s" % (version, time.strftime("%Y%m%dT%H%M%SZ", time.gmtime(ctx.now())))
            # Audit first, then move (renameat: never a symlink's target).
            audit(ctx, version, "SESSION-CANCELLED-BY-ADMIN",
                  detail="base %s; %s; approved %s by %s; no signatures; moved to sessions/%s" % (
                      sess.get("base_commit"), " ".join(sess.get("assets") or []),
                      iso(int(sess.get("approved", 0))), sess.get("by"), aside))
            rename_var(ctx, spath, aside)
        if restore is not None:
            audit(ctx, version, "LAST-VERSION-RESTORED-BY-ADMIN", detail="%s %s -> %s (%s)" % (
                "line %s last_version" % line if on_line else "last_version",
                version, restore[0] if restore[0] is not None else "none", restore[1]))
            if on_line:
                audit_line(ctx, line, "LINE-LAST-VERSION-RESTORED-BY-ADMIN",
                           detail="%s -> %s (%s's session cancelled; %s); by %s" % (
                               version, restore[0] if restore[0] is not None else "none", version, restore[1],
                               admin_by()))
                rec = lines.setdefault(line, {})
                if restore[0] is None:
                    rec.pop("last", None)
                else:
                    rec["last"] = restore[0]
                save_lines(ctx, lines)
            else:
                lv = os.path.join(ctx.state, "last_version")
                if restore[0] is None:
                    unlink_var(ctx, lv)
                else:
                    write_file(ctx, lv, restore[0] + "\n")
    if aside is not None:
        say("%s's approval session cancelled (audited); the file is kept as sessions/%s" % (version, aside))
    if restore is not None:
        say("%s is %s again (was %s): a new approval for %s works"
            % (what, restore[0] if restore[0] is not None else "unset", version, version))
    else:
        say("%s stays %s" % (what, last))


RESET_UNPUBLISHED_EVENT = "RELEASE-RESET-UNPUBLISHED-BY-ADMIN"


def admin_reset_unpublished(ctx, args):
    """Break-glass, for a version that was approved and signed under but
    NEVER published: a release run signed files, then a later step failed
    before any push, tag, GitHub release or feed (0.47.4, 12-09). Without
    this, the version's number is spent: its approval counts as used and
    the one-sha-per-asset registry refuses the fixed run's new bytes.

    --not-published is the admin's word; the checks behind it (no tag, no
    GitHub release, no feed naming the version) are made by
    scripts/k2sign/reset-unpublished.sh, which then calls this (the signer
    has no network). Under the lock it sets aside, never deletes, the
    session file, the asset registry and any compute evidence (each renamed
    to <name>.reset-<UTC time>), and records the fix in the audit log
    (RELEASE-RESET-UNPUBLISHED-BY-ADMIN). Nothing in the log is edited or
    removed: from that line on, the SIGNED lines before it no longer count
    as a use of the version's approval (release_signatures). state/
    last_version stays the version, so the re-run's approval is the normal
    replacement (no session file, last_version this version, unused).

    Refused when a later version has been approved (state/last_version
    above it), and when the version has nothing to reset."""
    usage = "reset-unpublished <version> --not-published"
    attested = False
    rest = []
    for a in args:
        if a == "--not-published":
            attested = True
        elif a.startswith("--"):
            raise Usage("reset-unpublished: unknown flag %s" % a)
        else:
            rest.append(a)
    if len(rest) != 1:
        raise Usage(usage)
    version = check_version(rest[0])
    if not attested:
        raise Refused("reset-unpublished needs --not-published: your word that v%s has no tag, no GitHub release "
                      "and no update feed naming it. Run scripts/k2sign/reset-unpublished.sh %s, which checks all "
                      "three first" % (version, version))
    check_pins(ctx)
    stamp = time.strftime("%Y%m%dT%H%M%SZ", time.gmtime(ctx.now()))
    moved = []
    with Locked(ctx):
        state_dirs(ctx)
        last = last_version(ctx)
        # Per release line: on a maintenance line the bar is that line's last
        # version (state/last_version is the newest line's).
        line = version_line(version)
        lines = load_lines(ctx)
        what = "state/last_version"
        if (last is not None and version_line(last) != line
                and (lines.get(line) or {}).get("maintenance") is not None):
            last = (lines.get(line) or {}).get("last")
            what = "release line %s's last version" % line
        if last is not None and vtuple(last) > vtuple(version):
            raise Refused("%s is %s, above %s: a version older than the last one approved is never "
                          "reset" % (what, last, version))
        spath = session_path(ctx, version)
        apath = os.path.join(ctx.state, "assets", version + ".tsv")
        cpath = compute_state_path(ctx, version)
        # read_var: never through a symlink or a hard link.
        raw, reg, comp = read_var(ctx, spath), read_var(ctx, apath), read_var(ctx, cpath)
        sess = json.loads(raw.decode()) if raw is not None else None
        if sess is not None and sess.get("version") != version:
            raise Refused("%s holds a session for %r: refused" % (spath, sess.get("version")))
        counted = [s for s in release_signatures(ctx, version) if s.startswith("audit: ")]
        if raw is None and reg is None and comp is None and not counted:
            raise Refused("%s has nothing to reset (no session file, no asset registry, no compute evidence, and no "
                          "signature in the audit log since its last reset)" % version)
        for path, data in ((spath, raw), (apath, reg), (cpath, comp)):
            if data is None:
                continue
            aside = "%s.reset-%s" % (os.path.basename(path), stamp)
            if os.path.lexists(os.path.join(os.path.dirname(path), aside)):
                raise Refused("%s/%s already exists: refused (run it again in a second)" % (os.path.dirname(path), aside))
            moved.append((path, aside))
        held = []
        for line in (reg or b"").decode().splitlines():
            if line.strip():
                a, _, s = line.partition("\t")
                held.append("%s %s" % (a, s))
        where = lambda p, a: "%s/%s" % (os.path.basename(os.path.dirname(p)), a)
        summary = (json.loads(comp.decode()).get("summary") or {}) if comp is not None else {}
        detail = "reset: %s was never published (no tag, no release, no feed entry); set aside: %s; registry held: %s; " \
                 "session: %s; compute evidence: %s; %d earlier SIGNED line(s) stay in this log and no longer count" % (
                     version, ", ".join(where(p, a) for p, a in moved) or "nothing",
                     ", ".join(held) or "none",
                     ("base %s, %s signature(s), approved %s by %s" % (sess.get("base_commit"), sess.get("count"),
                                                                       iso(int(sess.get("approved", 0))), sess.get("by"))
                      if sess is not None else "none"),
                     ("tree %s" % summary.get("tree") if comp is not None else "none"), len(counted))
        # Audit first, then move (renameat: never a symlink's target; never replaces anything).
        audit(ctx, version, RESET_UNPUBLISHED_EVENT, detail=detail)
        for path, aside in moved:
            rename_var(ctx, path, aside)
    for path, aside in moved:
        say("set aside: %s -> %s" % (path, aside))
    say("%s reset (recorded in audit/%s/signatures.tsv as %s); %s stays %s: the re-run asks for one "
        "approval (a replacement) and signs its own bytes" % (version, version, RESET_UNPUBLISHED_EVENT, what,
                                                              last or "unset"))


def versions_used_on_line(ctx, line):
    """The versions on <line> whose number is taken: a live session file,
    or a release signature that counts (release_signatures: the audit log
    since the last reset, and the asset registry). Versions given back
    (cancel-session, reset-unpublished) aren't."""
    found = set()
    for sub in ("sessions", "assets"):
        dfd = var_dirfd(ctx, "state/" + sub, create=False)
        if dfd is None:
            continue
        try:
            names = os.listdir(dfd) if os.listdir in os.supports_fd else os.listdir(os.path.join(ctx.state, sub))
        finally:
            os.close(dfd)
        for n in names:
            v = n[:-5] if n.endswith(".json") else n[:-4] if n.endswith(".tsv") else None
            if v and VERSION_RE.match(v) and version_line(v) == line:
                found.add(v)
    dfd = var_dirfd(ctx, "audit", create=False)
    if dfd is not None:
        try:
            names = os.listdir(dfd) if os.listdir in os.supports_fd else os.listdir(ctx.audit_dir)
        finally:
            os.close(dfd)
        for v in names:
            if VERSION_RE.match(v) and version_line(v) == line and v not in found and release_signatures(ctx, v):
                found.add(v)
    return found


def admin_open_line(ctx, args):
    """Open an older release line (major.minor) as a maintenance line, so a
    version on it can be approved while main has moved to a newer line
    (K2 0.46.21 after K5 0.47.x). Records the line and the tag it starts
    from (the commit GitHub's tag names now, kept: a tag moved later
    changes nothing) in state/lines.json and appends
    RELEASE-LINE-OPENED-BY-ADMIN to audit/lines/<line>.tsv (who, when, the
    tag). From then on a version on the line must be above the line's last
    version (at least the tag's), and its release's base must be on
    GitHub's release/<line> and descend from the tag. Nothing earlier is
    changed: state/last_version (the newest line's) stays."""
    usage = "open-line <major.minor> --from-tag v<x.y.z> [--commit <40-hex sha the tag must name>]"
    tag = commit = None
    rest = []
    it = iter(args)
    for a in it:
        if a == "--from-tag":
            tag = next(it, None)
            if tag is None:
                raise Usage(usage)
        elif a == "--commit":
            commit = next(it, None)
            if commit is None or not BASE_RE.match(commit):
                raise Usage(usage)
        elif a.startswith("--"):
            raise Usage("open-line: unknown flag %s" % a)
        else:
            rest.append(a)
    if len(rest) != 1 or tag is None:
        raise Usage(usage)
    line = check_line(rest[0])
    if not tag.startswith("v") or not FINAL_VERSION_RE.match(tag[1:]):
        raise Usage("open-line: --from-tag must name a release tag v<x.y.z>, not %r" % tag)
    tv = tag[1:]
    if version_line(tv) != line:
        raise Refused("%s is not on release line %s" % (tag, line))
    check_pins(ctx)
    pol = load_policy(ctx)
    with Locked(ctx):
        state_dirs(ctx)
        glast = last_version(ctx)
        if glast is None:
            raise Refused("the signer has approved no version yet: every line is open as the newest; nothing to open")
        newest = version_line(glast)
        if line_tuple(line) >= line_tuple(newest):
            raise Refused("release line %s is %s line (last version %s): it needs no opening"
                          % (line, "the newest" if line == newest else "newer than the newest", glast))
        lines = load_lines(ctx)
        rec = lines.get(line) or {}
        m = rec.get("maintenance")
        if m is not None and m["state"] == "open":
            raise Refused("release line %s is already open as a maintenance line (from %s, %s, by %s)"
                          % (line, m["from_tag"], iso(int(m.get("opened", 0))), m.get("opened_by", "?")))
        # The tag's commit, from GitHub, as the signer's own token reads it.
        sha = tag_commit(ctx, pol, tv)
        if commit is not None and commit != sha:
            raise Refused("GitHub's %s names %s, not the --commit %s: refused" % (tag, sha, commit))
        used = versions_used_on_line(ctx, line)
        last = vmax(rec.get("last"), tv, *used)
        who = admin_by()
        new = {"state": "open", "from_tag": tag, "from_commit": sha, "opened": ctx.now(), "opened_by": who}
        if m is not None:
            # A line closed before and opened again: the earlier record is kept.
            rec.setdefault("history", []).append(m)
        rec["maintenance"] = new
        rec["last"] = last
        lines[line] = rec
        # Audit first, then the state.
        audit_line(ctx, line, LINE_OPENED_EVENT, tag, sha,
                   "opened as a maintenance line by %s; its last version is %s; a new version on it must be above "
                   "that, its base on %s and descended from %s; the newest line stays %s (last_version %s)%s"
                   % (who, last, line_branch(line), tag, newest, glast,
                      "; opened again (closed %s by %s)" % (iso(int(m.get("closed", 0))), m.get("closed_by", "?"))
                      if m is not None else ""))
        save_lines(ctx, lines)
    print(json.dumps({"line": line, "from_tag": tag, "from_commit": sha, "last": last, "branch": line_branch(line),
                      "opened_by": who}, sort_keys=True))
    say("release line %s is open as a maintenance line from %s (%s): its next version must be above %s, built from "
        "a base on GitHub's %s (recorded in audit/lines/%s.tsv as %s)"
        % (line, tag, sha[:12], last, line_branch(line), line, LINE_OPENED_EVENT))


def admin_close_line(ctx, args):
    """Close a maintenance line: no new approval on it (fresh, replacement
    or re-approval) until an admin opens it again. A session already open
    keeps signing until it expires (a release in flight finishes). Audited
    as RELEASE-LINE-CLOSED-BY-ADMIN; the line's record is kept."""
    if len(args) != 1:
        raise Usage("close-line <major.minor>")
    line = check_line(args[0])
    check_pins(ctx)
    with Locked(ctx):
        state_dirs(ctx)
        lines = load_lines(ctx)
        rec = lines.get(line) or {}
        m = rec.get("maintenance")
        if m is None or m["state"] != "open":
            raise Refused("release line %s is not open as a maintenance line%s" % (
                line, " (closed %s by %s)" % (iso(int(m.get("closed", 0))), m.get("closed_by", "?")) if m else ""))
        who = admin_by()
        m["state"], m["closed"], m["closed_by"] = "closed", ctx.now(), who
        audit_line(ctx, line, LINE_CLOSED_EVENT, m["from_tag"], m["from_commit"],
                   "closed by %s; its last version is %s; opened %s by %s"
                   % (who, rec.get("last"), iso(int(m.get("opened", 0))), m.get("opened_by", "?")))
        save_lines(ctx, lines)
    say("release line %s is closed (recorded in audit/lines/%s.tsv as %s): no new approval on it; a session already "
        "open signs until it expires" % (line, line, LINE_CLOSED_EVENT))


def admin_azure_keygen(ctx, args):
    """This Mac's Azure credential: an RSA key made here and never shown, plus a
    self-signed certificate holding only its public half, printed for the upload."""
    if args:
        raise Usage("azure-keygen")
    check_pins(ctx)
    mkdirs(ctx, ctx.keys)
    key, crt, secret = azure_paths(ctx)
    if os.path.exists(key) or os.path.exists(crt):
        raise Refused("this Mac already has an Azure credential in %s. To replace it, delete its certificate in Entra first, then: sudo rm %s %s" % (ctx.keys, key, crt))
    host = re.sub(r"[^A-Za-z0-9.-]", "", os.uname().nodename) or "mac"
    with Scratch(ctx) as d:
        k = os.path.join(d, "k")
        c = os.path.join(d, "c")
        days = "730"
        rc, out, err = run([OPENSSL, "req", "-x509", "-newkey", "rsa:3072", "-nodes", "-sha256", "-days", days,
                            "-keyout", k, "-out", c, "-subj", "/CN=k5-release-signer %s" % host])
        if rc != 0:
            raise Refused("openssl could not make the key (%s)" % first_line(err))
        os.chmod(k, 0o600)
        key_data, crt_data = open(k, "rb").read(), open(c, "rb").read()
    write_file(ctx, key, key_data)
    write_file(ctx, crt, crt_data, 0o644)
    sys.stdout.write(crt_data.decode())
    der = pem_der(crt)
    say("Azure credential made in %s; the private key stays there. The certificate on stdout is public." % ctx.keys)
    # Entra lists a certificate credential by its SHA-1 thumbprint: compare it after the upload.
    say("thumbprint (SHA-1, as Entra shows it): %s" % hashlib.sha1(der).hexdigest().upper())
    say("x5t#S256 (what each token request names): %s" % b64u(hashlib.sha256(der).digest()))
    say("Upload it: Entra > App registrations > the signer app > Certificates & secrets > Upload certificate. It lasts %s days." % days)


def admin_azure_secret(ctx, args):
    """The fallback when Entra won't take a certificate credential: a client secret,
    read without echo (or from stdin), kept 0600."""
    if args not in ([], ["--stdin"]):
        raise Usage("azure-secret [--stdin]")
    check_pins(ctx)
    mkdirs(ctx, ctx.keys)
    if args:
        value = sys.stdin.readline().strip()
    else:
        import getpass
        value = getpass.getpass("Azure client secret (not shown): ").strip()
    if not value or any(c.isspace() for c in value):
        raise Refused("that doesn't look like a client secret")
    write_file(ctx, list(azure_paths(ctx))[2], value + "\n")
    say("Azure client secret saved in %s. A certificate credential (azure-keygen), if present, is used first." % ctx.keys)


ADMIN_VERBS = {"set-approver": admin_set_approver, "repin": admin_repin, "approve": admin_approve,
               "generate-u2": admin_generate_u2, "import": admin_import, "set-gh-token": admin_set_gh_token,
               "pin-compute-controller": admin_pin_compute_controller, "pin-compute-node": admin_pin_compute_node,
               "unpin-compute-node": admin_unpin_compute_node, "clear-compute-evidence": admin_clear_compute_evidence,
               "cancel-session": admin_cancel_session, "reset-unpublished": admin_reset_unpublished,
               "open-line": admin_open_line, "close-line": admin_close_line,
               "add-approver": admin_add_approver,
               "remove-approver": admin_remove_approver, "list-approvers": admin_list_approvers,
               "enrol-challenge": admin_enrol_challenge,
               "azure-keygen": admin_azure_keygen, "azure-secret": admin_azure_secret,
               "generate-image-key": admin_generate_image_key, "remove-image-key": admin_remove_image_key}


def main(argv):
    # install.sh's way to write jre.manifest. Reads a folder, touches nothing; the
    # wrappers always pass signer or admin, so sudo can't reach it.
    if len(argv) == 3 and argv[1] == "jre-manifest":
        sys.stdout.write(jre_manifest(argv[2]))
        return EXIT_OK
    if len(argv) < 2 or argv[1] not in ("signer", "admin"):
        say("usage: run through /usr/local/libexec/k2sign/k2sign or k2sign-admin")
        return EXIT_USAGE
    admin = argv[1] == "admin"
    # A rehearsal build (K5_REHEARSAL set, to any value, even empty) is never
    # signed. The wrappers start this with env -i, so it arrives only when
    # this file runs outside them; the wrappers and the release scripts
    # refuse it first.
    if "K5_REHEARSAL" in os.environ:
        sys.stderr.write("\033[1;31mk2sign: refused: K5_REHEARSAL is set: a rehearsal build is not for anyone and is never signed\033[0m\n")
        return EXIT_REFUSED
    verbs = ADMIN_VERBS if admin else SIGNER_VERBS
    rest = argv[2:]
    try:
        if not rest or rest[0] not in verbs:
            raise Usage("verbs: " + " ".join(sorted(verbs)))
        ctx = Ctx(admin)
        verbs[rest[0]](ctx, rest[1:])
        return EXIT_OK
    except Usage as e:
        say("usage: %s" % e)
        return EXIT_USAGE
    except Refused as e:
        sys.stderr.write("\033[1;31mk2sign: refused: %s\033[0m\n" % e)
        return EXIT_REFUSED
    except Exception as e:  # anything unexpected is an internal error, never success
        say("internal error: %s: %s" % (type(e).__name__, e))
        return EXIT_INTERNAL


if __name__ == "__main__":
    sys.exit(main(sys.argv))
