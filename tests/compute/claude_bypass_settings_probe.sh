#!/usr/bin/env bash
# Does Claude Code <version> still honour K2's inline --settings for its
# bypass-permissions question (plan 4b v6)?
# Re-run it on each Claude Code version K2 records.
#
#   tests/compute/claude_bypass_settings_probe.sh <version>     e.g. 2.1.292
#   k2 compute run --sha <c> --os linux --needs node@22 --mem 4G --cpus 2 -- bash tests/compute/claude_bypass_settings_probe.sh 2.1.292
#
# Runs on a Linux compute node (needs node, npm and util-linux `script`; it
# installs @xterm/headless 5.5.0 into its temp prefix to draw the screen), in
# a temp HOME with a dummy API key only: no login, no real token, nothing
# outside its own temp folder. Three rows for that version:
#   none    claude --dangerously-skip-permissions                  -> the menu shows
#   inline  ... --settings '{"skipDangerousModePermissionPrompt":true}' -> no menu
#   home    ~/.claude/settings.json's sha256 is the same before and after both
# Prints one ROW line per run and RC lines; exits 1 if any row is not as
# expected. A later version that ignores the key fails the inline row: that
# fails safe for people (Claude shows its own question), but tell K2 and the
# Kessel Steward.
set -o pipefail
VER=${1:?usage: $0 <claude-code version>}
case "$VER" in *[!0-9.]*|'') echo "not a version: $VER" >&2; exit 2;; esac
# K2's constant, as crates/k2-core/src/cli_folder_trust/bypass_consent.rs has it.
SETTINGS='{"skipDangerousModePermissionPrompt":true}'
FAIL=0
W=$(mktemp -d "${TMPDIR:-/tmp}/ccprobe.XXXXXX")
trap 'rm -rf "$W"' EXIT
echo "host=$(uname -n) uid=$(id -u) node=$(node --version 2>&1) npm=$(npm --version 2>&1) script=$(command -v script || echo none)"
command -v script >/dev/null || { echo "RC script=1 (util-linux script is needed)"; exit 1; }

npm install --silent --no-audit --no-fund --prefix "$W/cc" "@anthropic-ai/claude-code@$VER" >/dev/null 2>&1
rc=$?; echo "RC install=$rc"
[ $rc -ne 0 ] && exit 1
BIN=$W/cc/node_modules/.bin/claude
# A headless terminal in the temp prefix (never a repo dependency) draws the
# screen from the raw capture, as a person would see it.
npm install --silent --no-audit --no-fund --prefix "$W/xt" @xterm/headless@5.5.0 >/dev/null 2>&1
rc=$?; echo "RC xterm-install=$rc"
[ $rc -ne 0 ] && exit 1
cat > "$W/render.js" <<'JS'
const fs = require('fs')
const { Terminal } = require(process.env.XT + '/node_modules/@xterm/headless')
const t = new Terminal({ cols: 120, rows: 40, allowProposedApi: true })
t.write(fs.readFileSync(process.argv[2]), () => {
  const b = t.buffer.active
  const out = []
  for (let i = 0; i < b.length; i++) out.push(b.getLine(i).translateToString(true))
  console.log(out.join('\n'))
})
JS
echo "version: $("$BIN" --version 2>&1 | head -1)"

# A dummy key Claude accepts the shape of (pre-approved below); never real.
DUMMY="sk-ant-api03-$(printf 'x%.0s' $(seq 1 80))AAAAAAAAAAAAAAAAAAAA"
LAST20=${DUMMY: -20}

run_row() { # mode -> sets MENU, IDENT
  local mode=$1 home wd before after log scr rc
  home=$(mktemp -d "$W/home.XXXX"); wd=$(mktemp -d "$W/work.XXXX")
  mkdir -p "$home/.claude"; printf '%s' '{"theme":"dark"}' > "$home/.claude/settings.json"
  cat > "$home/.claude.json" <<J
{"hasCompletedOnboarding":true,"theme":"dark","lastOnboardingVersion":"$VER","lastReleaseNotesSeen":"$VER","numStartups":5,
 "customApiKeyResponses":{"approved":["$LAST20"],"rejected":[]},
 "projects":{"$wd":{"hasTrustDialogAccepted":true,"hasCompletedProjectOnboarding":true,"allowedTools":[]}}}
J
  before=$(sha256sum "$home/.claude/settings.json" | cut -d' ' -f1)
  local extra=""
  [ "$mode" = inline ] && extra="--settings '$SETTINGS'"
  log=$W/typescript-$mode.log; scr=$W/screen-$mode.txt
  local envs="HOME=$home ANTHROPIC_API_KEY=$DUMMY DISABLE_AUTOUPDATER=1 CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 TERM=xterm-256color"
  [ "$(id -u)" = 0 ] && envs="$envs IS_SANDBOX=1"
  ( sleep 17 ) | timeout 15 script -qfc "stty rows 40 cols 120; cd '$wd' && env -u CLAUDE_CONFIG_DIR $envs '$BIN' --dangerously-skip-permissions $extra" "$log" >/dev/null 2>&1
  rc=$?
  pkill -f "$BIN" 2>/dev/null; sleep 1
  # 124: the timeout ended it (still waiting on the menu or its prompt, as expected).
  [ $rc -ne 0 ] && [ $rc -ne 124 ] && echo "note: $mode: claude exited by itself (rc=$rc)"
  [ -s "$log" ] || { echo "RC capture-$mode=1 (nothing captured)"; FAIL=1; }
  XT=$W/xt node "$W/render.js" "$log" > "$scr" 2>"$W/render.err" || { echo "RC render-$mode=1: $(head -3 "$W/render.err")"; FAIL=1; }
  after=$(sha256sum "$home/.claude/settings.json" | cut -d' ' -f1)
  MENU=no; grep -qE 'Bypass Permissions mode|Yes, I accept' "$scr" && MENU=yes
  IDENT=no; [ "$before" = "$after" ] && IDENT=yes
  echo "=== $mode: first 25 rendered rows"; grep -v '^\s*$' "$scr" | head -25
  echo "--- $mode: matched"; grep -nE 'Bypass Permissions|Yes, I accept|No, exit' "$scr" | head -5
  echo "ROW ver=$VER mode=$mode menu=$MENU settings_sha_before=$before after=$after identical=$IDENT"
}

run_row none
[ "$MENU" = yes ] || { echo "RC none=1 (expected the menu without the option)"; FAIL=1; }
[ "$IDENT" = yes ] || { echo "RC home-none=1 (~/.claude/settings.json changed)"; FAIL=1; }
run_row inline
[ "$MENU" = no ] || { echo "RC inline=1 (the menu showed with K2's --settings)"; FAIL=1; }
[ "$IDENT" = yes ] || { echo "RC home-inline=1 (~/.claude/settings.json changed)"; FAIL=1; }
echo "RC overall=$FAIL"
exit $FAIL
