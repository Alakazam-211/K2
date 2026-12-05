"""windows-authenticode-gate.py: check a signed Windows installer and what's inside it.
Called by k2_ac_gate in windows-authenticode-gate.sh, which unpacks the installer first.

  windows-authenticode-gate.py <reader> <setup> <unpacked dir> <publisher> <roots> <status json>

Exit 0 and a summary line when all of it holds; else exit 1, one line per problem.

Checks:
  - the installer and every program inside it are signed, whole, by exactly <publisher>,
    timestamped, chained to <roots>;
  - the programs inside are exactly the ones the brand ships (12 for K2; 13 for K5, with
    k5-cli.exe and the app named k5-app.exe), the brand read from the setup's name, found by content (MZ), whatever
    their file names end in;
  - every one is an output of THIS release's signing session (the status JSON from
    `k2sign status`), so a file signed for an older release doesn't pass;
  - the alarm: every signature the session made for an unpinned role is in this
    installer. frpc and the plugins are exact known bytes, so an extra signature of
    those signs nothing new. A k2.exe, daemon, uninstaller or installer signature that
    didn't ship is a program signed in the publisher's name that nobody can account
    for. A re-run inside the session is the honest cause: then name the hashes in
    K2_WIN_ACK_UNSHIPPED (comma-separated), after reading the audit log.
"""
import hashlib
import json
import os
import subprocess
import sys

reader, setup, unpacked, publisher, roots, status_path = sys.argv[1:7]
SETUP_NAME = os.path.basename(setup)
PLUGINS = ("System.dll", "nsDialogs.dll", "StartMenu.dll", "NSISdl.dll", "nsis_tauri_utils.dll")
# What 7-Zip shows inside a Tauri 2.12 NSIS installer -> the signer's role for it.
WORKERS = ("k2-export", "k2-deckrender", "k2-scenerender")
# The brand, from the setup's name (the signer decides it the same way, from the approval).
if SETUP_NAME.startswith("K5_"):
    EXPECTED = {"k5-app.exe": "gui", "k5-cli.exe": "cli"}
elif SETUP_NAME.startswith("K2_"):
    EXPECTED = {"k2.exe": "gui"}
else:
    print("%s is neither brand's setup (K2_ or K5_)" % SETUP_NAME, file=sys.stderr)
    sys.exit(1)
EXPECTED.update({"k2-daemon.exe": "daemon", "frpc.exe": "frpc", "uninstall.exe": "uninstaller"})
for _w in WORKERS:
    EXPECTED[_w + ".exe"] = "worker:" + _w
for _p in PLUGINS:
    EXPECTED["$PLUGINSDIR/" + _p] = "nsis-plugin:" + _p
# Every key with no independent check: a signature of one that didn't ship raises the alarm.
UNPINNED = ("gui", "daemon", "cli", "uninstaller", "installer") + tuple("worker:" + _w for _w in WORKERS)
problems = []


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def check_signature(path, label):
    p = subprocess.run([sys.executable, "-I", reader, "facts", path, "--roots", roots],
                       stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=300)
    if p.returncode == 3:
        return problems.append("%s is not a Windows executable" % label)
    if p.returncode != 0:
        return problems.append("%s: could not read its signature (%s)" % (label, p.stderr.decode(errors="replace").strip()))
    f = json.loads(p.stdout)
    if not f["signed"]:
        return problems.append("%s is not Authenticode-signed" % label)
    if f["problems"]:
        return problems.append("%s: %s" % (label, f["problems"][0]))
    if f["subject_o"] != publisher:
        return problems.append("%s is signed by O=%s, expected O=%s" % (label, f["subject_o"], publisher))
    if not f["timestamp"]:
        return problems.append("%s has no timestamp countersignature" % label)


check_signature(setup, SETUP_NAME)
if problems:
    # The installer itself is wrong: nothing inside it can change that.
    print("\n".join(problems), file=sys.stderr)
    sys.exit(1)

programs = {}
for dirpath, dirs, files in os.walk(unpacked):
    for n in files:
        full = os.path.join(dirpath, n)
        with open(full, "rb") as f:
            is_pe = f.read(2) == b"MZ"
        if is_pe:
            programs[os.path.relpath(full, unpacked)] = full

for rel in sorted(EXPECTED):
    if rel not in programs:
        problems.append("%s is missing from the installer" % rel)
for rel in sorted(programs):
    if rel not in EXPECTED:
        problems.append("%s inside the installer is not a program K2 ships" % rel)
    check_signature(programs[rel], "%s inside the installer" % rel)

with open(status_path) as f:
    status = json.load(f)
signed = ((status.get("session") or {}).get("ac_signed")) or {}
outs = {key: [o for entry in entries for o in entry["out"]] for key, entries in signed.items()}

shipped = {"installer": sha256(setup)}
for rel, full in programs.items():
    if rel in EXPECTED:
        shipped[EXPECTED[rel]] = sha256(full)
for key, sha in sorted(shipped.items()):
    if sha not in outs.get(key, []):
        problems.append("%s (%s) is signed, but this release's signing session never signed those bytes" % (key, sha))

ack = {x for x in os.environ.get("K2_WIN_ACK_UNSHIPPED", "").split(",") if x}
for key, entries in sorted(signed.items()):
    if key not in UNPINNED and not key.startswith("nsis-plugin:") and key != "frpc":
        problems.append("ALARM: this session signed an unknown role %s" % key)
    if key not in UNPINNED:
        continue
    for entry in entries:
        for sha in entry["out"]:
            if sha != shipped.get(key) and sha not in ack:
                problems.append(
                    "ALARM: a %s signature that did not ship: output %s, input %s. This session signed a program in the "
                    "publisher's name that isn't in this installer. Read the audit log (/var/k2sign/audit). If it was a re-run "
                    "of this build, re-run with K2_WIN_ACK_UNSHIPPED=%s; if you can't account for it, delete the signing "
                    "credential in Entra." % (key, sha, entry["in"], sha))

if problems:
    print("\n".join(problems), file=sys.stderr)
    sys.exit(1)
print("  %s and the %d programs inside it are signed by O=%s, timestamped, chained, and every signature in this session shipped."
      % (SETUP_NAME, len(programs), publisher))
