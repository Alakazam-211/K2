#!/usr/bin/env bash
# 0.46.19 Jobs UI (prd-heartbeat-when-v1 S6): the bites. Each one breaks one
# rule in the source, runs the test that pins it, and expects it to FAIL;
# then the file is put back. Run on a compute node from a clean checkout of
# the branch: bash scripts/test/jobs-ui-bites.sh
set -uo pipefail
cd "$(dirname "$0")/../.."
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
pass=0; fail=0

# bite <name> <crate> <file> <python replace: old> <new> <cargo test filter>
bite() {
    local name="$1" crate="$2" file="$3" old="$4" new="$5" filter="$6"
    case "$name" in *"${BITES:-}"*) ;; *) return ;; esac
    cp "$file" "/tmp/bite.bak"
    if ! python3 - "$file" "$old" "$new" <<'PY'
import sys
p, old, new = sys.argv[1:4]
s = open(p).read()
if old not in s:
    sys.exit(1)
open(p, "w").write(s.replace(old, new, 1))
PY
    then
        echo "BITE $name: the line to break wasn't found (stale bite)"; fail=$((fail + 1)); cp /tmp/bite.bak "$file"; return
    fi
    # A filter that names no test runs none and passes: "NOT caught", loud.
    if cargo test -p "$crate" --lib "$filter" >/tmp/bite.log 2>&1; then
        echo "BITE $name: NOT caught (the test still passes)"; fail=$((fail + 1))
    elif grep -q "error\[E" /tmp/bite.log; then
        echo "BITE $name: didn't compile"; grep -E -A6 "error\[E" /tmp/bite.log | head -20; fail=$((fail + 1))
    else
        echo "BITE $name: caught"; pass=$((pass + 1))
    fi
    cp /tmp/bite.bak "$file"
}

R=crates/k2-daemon/src/jobs/routes.rs
bite "a Member login can change a job" k2-daemon "$R" \
    "if !w.can_manage() && !read_only_route(path) {" "if false {" \
    "job_passports_are_refused_and_members_only_read"
bite "a Member login can't read jobs" k2-daemon "$R" \
    "        Actor::Login { role: Role::Member, .. } => Ok(Who::Reader),
" "" \
    "job_passports_are_refused_and_members_only_read"
bite "a Member login may pause every job" k2-daemon "$R" \
    "        Who::Agent { .. } | Who::Reader => Err(err(\"owner_only\", 403, \"pausing every job" "        Who::Reader => Ok(()),
        Who::Agent { .. } => Err(err(\"owner_only\", 403, \"pausing every job" \
    "who_may_list_every_workspace_and_pause_all"
bite "show sends any number of runs" k2-daemon "$R" \
    "Ok(n) if n >= 1 => Ok(n.min(SHOW_RUNS_MAX))," "Ok(n) if n >= 1 => Ok(n)," \
    "show_takes_runs_1_to_50"
bite "jobs_changed isn't coalesced" k2-daemon crates/k2-daemon/src/jobs/events.rs \
    "        if slot.trailing {
            return Offer::Folded;
        }" "" \
    "five_changes_in_100ms_are_one_frame_and_a_trailing_one"

S=crates/k2-core/src/schedule_text.rs
bite "Mon–Fri isn't Weekdays" k2-core "$S" \
    "        return \"Weekdays\".to_string();" "        return \"Mon–Fri\".to_string();" \
    "schedule_text::tests::clock_rows"
bite "a cron is half-translated" k2-core "$S" \
    "return (min == \"0\" && (1..24).contains(&n))" "return ((1..24).contains(&n))" \
    "schedule_text::tests::cron_rows"
bite "11 is 11st" k2-core "$S" \
    "        (_, 11..=13) => \"th\",
" "" \
    "schedule_text::tests::time_rules"
bite "a time keeps :00" k2-core "$S" \
    "    if m == 0 {
        format!(\"{h12} {ap}\")" "    if m == 99 {
        format!(\"{h12} {ap}\")" \
    "schedule_text::tests::clock_rows"
bite "a whole-day window is shown" k2-core "$S" \
    "    if matches!(start, \"00:00\" | \"0:00\") && matches!(end, \"23:59\" | \"24:00\") {
        return None;
    }" "" \
    "schedule_text::tests::hourly_windows"
bite "a wake-when slot keeps its capital" k2-core "$S" \
    "Some(c) => format!(\"Checks {}{}\", c.to_ascii_lowercase(), cs.as_str())," "Some(c) => format!(\"Checks {c}{}\", cs.as_str())," \
    "schedule_text::tests::wake_when_words"

echo ""
echo "bites: $pass caught, $fail not"
[ "$fail" -eq 0 ]
