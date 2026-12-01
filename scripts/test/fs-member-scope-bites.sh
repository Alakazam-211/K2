#!/usr/bin/env bash
# 0.46.20 files gate (crates/k2-daemon/src/fs_scope.rs): the bites. Each one
# breaks one rule in the source, runs the test that pins it, and expects it
# to FAIL; then the file is put back. Run on a compute node from a clean
# checkout of the branch:
#   bash scripts/test/fs-member-scope-bites.sh            # every bite
#   BITES_SET=lib bash scripts/test/fs-member-scope-bites.sh   # unit-test bites
#   BITES_SET=it  bash scripts/test/fs-member-scope-bites.sh   # end-to-end bites
#   BITES_PART=2/3 bash scripts/test/fs-member-scope-bites.sh  # every third bite, from the 2nd
# A bite rebuilds the daemon, so split a long run into parts (one job each,
# well under the 2 h job limit). Each result prints as it finishes.
set -uo pipefail
cd "$(dirname "$0")/../.."
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
pass=0; fail=0; seen=0
IT=fs_member_scope_integration
BAK=/tmp/fs-scope-bite.bak

# bite <set> <name> <crate> <test target: lib | integration name> <file> <old> <new> <test filter>
bite() {
    local set="$1" name="$2" crate="$3" target="$4" file="$5" old="$6" new="$7" filter="$8"
    case "${BITES_SET:-all}" in all|"$set") ;; *) return ;; esac
    case "$name" in *"${BITES:-}"*) ;; *) return ;; esac
    seen=$((seen + 1))
    if [ -n "${BITES_PART:-}" ]; then
        local k="${BITES_PART%/*}" n="${BITES_PART#*/}"
        [ $(( (seen - 1) % n + 1 )) -eq "$k" ] || return
    fi
    echo "BITE $name: running ($(date -u +%H:%M:%S))"
    cp "$file" "$BAK"
    if ! python3 - "$file" "$old" "$new" <<'PY'
import sys
p, old, new = sys.argv[1:4]
s = open(p).read()
if old not in s:
    sys.exit(1)
open(p, "w").write(s.replace(old, new, 1))
PY
    then
        echo "BITE $name: the line to break wasn't found (stale bite)"; fail=$((fail + 1)); restore "$file"; return
    fi
    local which=(--lib)
    [ "$target" = lib ] || which=(--test "$target")
    # A filter that names no test runs none and passes: "NOT caught", loud.
    if cargo test -p "$crate" "${which[@]}" "$filter" >/tmp/bite.log 2>&1; then
        echo "BITE $name: NOT caught (the test still passes)"; fail=$((fail + 1))
    elif grep -q "error\[E" /tmp/bite.log; then
        echo "BITE $name: didn't compile"; grep -E -A6 "error\[E" /tmp/bite.log | head -20; fail=$((fail + 1))
    else
        echo "BITE $name: caught"; pass=$((pass + 1))
    fi
    restore "$file"
}

# Put the file back from the copy and prove it with cmp; a file that isn't
# back stops the run (later bites would test a broken tree).
restore() {
    cp "$BAK" "$1"
    if ! cmp -s "$BAK" "$1"; then
        echo "RESTORE FAILED for $1: stopping"; exit 2
    fi
}

G=crates/k2-daemon/src/fs_scope.rs

# ── the path checks (unit tests) ──────────────────────────────────────
bite lib "K2's own folder isn't refused" k2-daemon lib "$G" \
    "        if in_k2(real) {" "        if false && in_k2(real) {" \
    "fs_scope::tests::k2_home_and_credentials_are_refused_even_inside_a_workspace"
bite lib "credential folders aren't refused" k2-daemon lib "$G" \
    "        if k2_core::agent_fence::resolved_refusal(&fence, real, real).is_some() {" "        if false {" \
    "fs_scope::tests::k2_home_and_credentials_are_refused_even_inside_a_workspace"
bite lib "links aren't followed" k2-daemon lib "$G" \
    "    let mut real = dunce::canonicalize(existing).ok()?;" "    let mut real = existing.to_path_buf();" \
    "fs_scope::tests::a_link_inside_a_workspace_that_leads_out_is_refused"
bite lib "a .. past what exists is let through" k2-daemon lib "$G" \
    "        let name = existing.file_name()?;" "        let Some(name) = existing.file_name() else { existing = existing.parent()?; continue };" \
    "fs_scope::tests::resolve_follows_what_exists_and_appends_the_rest"
bite lib "a copied folder's links aren't walked" k2-daemon lib "$G" \
    "                    if let Some(c) = self.refusal_for(&target) {
                        return Err(c);
                    }" "" \
    "fs_scope::tests::a_copied_folder_with_a_link_out_is_refused"
bite lib "an output beside the workspace folder is let through" k2-daemon lib "$G" \
    "                    if let Some(c) = reach.refusal_for(folder) {
                        return Err(c);
                    }" "" \
    "fs_scope::tests::outputs_next_to_the_workspace_folder_are_refused"
bite lib "an unknown files route passes" k2-daemon lib "$G" \
    "        None => Head::Refuse(Category::UnreviewedRoute)," "        None => Head::Pass," \
    "fs_scope::tests::unknown_fs_route_is_refused_for_a_member_and_passes_for_others"
bite lib "a git repo's root isn't checked" k2-daemon lib "$G" \
    "                    if let Some((_, root)) = k2_core::git_changes::repo_key_and_root(&raw) {" \
    "                    if let Some((_, root)) = None::<(String, String)> {" \
    "fs_scope::tests::a_git_route_needs_its_folder_and_the_repo_root_in_reach"
bite lib "a git route with no folder passes" k2-daemon lib "$G" \
    "                if named.is_empty() || named.iter().any(|v| v.trim().is_empty()) {" "                if false {" \
    "fs_scope::tests::a_git_route_needs_its_folder_and_the_repo_root_in_reach"
bite lib "the audit line isn't rate-limited" k2-daemon lib "$G" \
    "            if now.duration_since(*last) < AUDIT_WINDOW {" "            if false {" \
    "fs_scope::tests::audit_limiter_writes_one_line_a_minute_per_login_and_route_and_counts_the_rest"

# ── archives (k2-core) ────────────────────────────────────────────────
X=crates/k2-core/src/fs_extract.rs
bite lib "a link out is found only halfway through the extraction" k2-core lib "$X" \
    "        if entry.is_symlink() {
            let target = read_link_target(&mut entry, &raw_name)?;" "        if false {
            let target = read_link_target(&mut entry, &raw_name)?;" \
    "fs_extract::tests::extract_refuses_whole_archive_with_link_out_then_file_through_it"
bite lib "an entry's final path isn't checked" k2-core lib "$X" \
    "    if real.starts_with(dest_real) {" "    if true {" \
    "fs_extract::tests::entry_final_path_is_checked_with_links_followed"

# ── follow-ons (sets lib2 / it2): adding workspaces, hires, small routes,
# a route's project folder ────────────────────────────────────────────
bite lib2 "a Member names any folder as a workspace" k2-daemon lib "$G" \
    "                    if !reach.roots.contains(&real) {" "                    if false {" \
    "fs_scope::tests::adding_a_workspace_needs_a_registered_folder_and_open_in_needs_an_admin"
bite lib2 "a Member's hire lands anywhere" k2-daemon lib crates/k2-daemon/src/hire_routes.rs \
    "    } else if matches!(who, Who::Login { role, .. } if *role < Role::Admin) {" "    } else if false {" \
    "hire_routes::tests::a_member_s_hire_lands_only_in_the_hire_root"
bite lib2 "skills/remove takes a path" k2-core lib crates/k2-core/src/skills/crud.rs \
    "    if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_') {
        return Err(\"Skill name must be alphanumeric (hyphens and underscores allowed)\".to_string());
    }
    let dir = skill_dir(project_path, name);
    if !dir.exists() {" "    let dir = skill_dir(project_path, name);
    if !dir.exists() {" \
    "skills::crud::tests::remove_refuses_a_name_that_is_a_path"
bite lib2 "a skill layer name is any name" k2-core lib crates/k2-core/src/skill_layers.rs \
    "    if !plain {" "    if false && !plain {" \
    "skill_layers::tests::layer_names_stay_in_their_folder"
bite lib2 "themes/delete reads the name, not where it is" k2-core lib crates/k2-core/src/themes.rs \
    "    if real_parent != real_dir {" "    if false && real_parent != real_dir {" \
    "themes::tests::delete_refuses_a_climb_out_or_a_linked_folder"
bite it2 "adding a workspace is open to Members" k2-daemon "$IT" "$G" \
    "            Rule::Names(&[Registered(\"path\")])" "            Rule::Open" \
    "member_adds_no_workspace_and_opens_no_program"
bite it2 "open-in is open to Members" k2-daemon "$IT" "$G" \
    "\"/cli/projects/open-in-editor\" | \"/cli/projects/open-in-finder\" | \"/cli/projects/open-in-terminal\" => Rule::NeedsAdmin," \
    "\"/cli/projects/open-in-editor\" | \"/cli/projects/open-in-finder\" | \"/cli/projects/open-in-terminal\" => Rule::Open," \
    "member_adds_no_workspace_and_opens_no_program"
bite it2 "a route's project folder is any folder" k2-daemon "$IT" crates/k2-daemon/src/cli.rs \
    "                crate::fs_scope::project_param_check(params, v)?;" "" \
    "a_route_s_project_folder_is_a_workspace_for_a_member"

# ── review follow-ons (sets lib3 / it3): bodies, workspace config, hard
# links, the sweep, and the remaining route groups (S4) ───────────────
bite lib3 "a hard link is let through" k2-daemon lib "$G" \
    "            if std::fs::symlink_metadata(real).is_ok_and(|m| m.is_file() && m.nlink() > 1) {" "            if false {" \
    "fs_scope::tests::a_file_with_a_second_name_is_refused"
bite lib3 "a workspace's own K2 folder is open" k2-daemon lib "$G" \
    "            if k2_core::paths::is_workspace_dot_dir(&name) {" "            if false {" \
    "fs_scope::tests::a_workspace_s_own_folder_and_its_git_settings_need_an_admin"
bite lib3 "writes into .git are open" k2-daemon lib "$G" \
    "            if self.write && name.trim_end_matches(['.', ' ']).eq_ignore_ascii_case(\".git\") {" "            if false {" \
    "fs_scope::tests::a_workspace_s_own_folder_and_its_git_settings_need_an_admin"
bite lib3 "a relative folder climbs out" k2-daemon lib "$G" \
    "                    } else if p.components().any(|c| matches!(c, std::path::Component::ParentDir)) {" "                    } else if false {" \
    "fs_scope::tests::relative_folders_lists_in_strings_and_command_lines"
bite lib3 "a JSON list in a string isn't read" k2-daemon lib "$G" \
    "            Ok(list) if v.trim_start().starts_with('[') => listed.extend(list)," "            Ok(list) if false => listed.extend(list)," \
    "fs_scope::tests::relative_folders_lists_in_strings_and_command_lines"
bite it3 "a body too deep for the gate passes unchecked" k2-daemon "$IT" "$G" \
    "            Ok(v @ serde_json::Value::Object(_)) => Ok(Some(v)),
            _ => Err(Category::UnreadableBody)," "            Ok(v @ serde_json::Value::Object(_)) => Ok(Some(v)),
            _ => Ok(None)," \
    "a_body_too_deep_for_the_gate_is_refused"
bite it3 "the sweep: a wiki or inbox folder is any folder" k2-daemon "$IT" "$G" \
    "        | \"/cli/inbox/respond\" | \"/cli/inbox/migrate\" => Rule::Names(&[Path(\"project\"), Path(\"project_path\")])," \
    "        | \"/cli/inbox/respond\" | \"/cli/inbox/migrate\" => Rule::Open," \
    "routes_that_name_a_folder_take_only_workspace_folders"
bite it3 "the sweep: a launch runs the caller's command" k2-daemon "$IT" "$G" \
    "        \"/cli/agents/launch\" => Rule::Names(&[Absent(\"command\")])," "        \"/cli/agents/launch\" => Rule::Open," \
    "routes_that_name_a_folder_take_only_workspace_folders"
bite it3 "the sweep: unpack registers a folder" k2-daemon "$IT" "$G" \
    "        \"/cli/clone/unpack\" => Rule::Refuse(Category::RegisterWorkspace)," "        \"/cli/clone/unpack\" => Rule::Open," \
    "routes_that_name_a_folder_take_only_workspace_folders"
bite it3 "rename: the new name isn't checked" k2-daemon "$IT" "$G" \
    "        \"/cli/fs/rename\" => Rule::Names(&[Path(\"old_path\"), Sibling(\"old_path\", \"new_name\")])," \
    "        \"/cli/fs/rename\" => Rule::Names(&[Path(\"old_path\")])," \
    "member_copies_and_moves_only_inside_a_workspace"
bite it3 "upload: the file name isn't checked" k2-daemon "$IT" "$G" \
    "        \"/cli/fs/upload-binary\" | \"/cli/fs/upload-chunk\" => Rule::Names(&[Path(\"dir\"), Joined(\"dir\", \"filename\")])," \
    "        \"/cli/fs/upload-binary\" | \"/cli/fs/upload-chunk\" => Rule::Names(&[Path(\"dir\")])," \
    "member_writes_only_inside_a_workspace"
bite it3 "create-untitled: the preferred name isn't checked" k2-daemon "$IT" "$G" \
    "        \"/cli/fs/create-untitled\" => Rule::Names(&[Path(\"dir\"), Joined(\"dir\", \"prefer\")])," \
    "        \"/cli/fs/create-untitled\" => Rule::Names(&[Path(\"dir\")])," \
    "member_writes_only_inside_a_workspace"
bite it3 "search-tree: any root" k2-daemon "$IT" "$G" \
    "        \"/cli/fs/search-tree\" => Rule::Names(&[Path(\"root\")])," "        \"/cli/fs/search-tree\" => Rule::Open," \
    "member_reads_only_inside_a_workspace"
bite it3 "duplicate: any folder" k2-daemon "$IT" "$G" \
    "        \"/cli/fs/duplicate\" => Rule::Names(&[Tree(\"path\"), FolderOf(\"path\")])," "        \"/cli/fs/duplicate\" => Rule::Open," \
    "member_copies_and_moves_only_inside_a_workspace"
bite it3 "download/token: any file" k2-daemon "$IT" "$G" \
    "        \"/cli/fs/download/token\" => Rule::Names(&[Path(\"path\")])," "        \"/cli/fs/download/token\" => Rule::Open," \
    "member_reads_only_inside_a_workspace"
bite it3 "worktree: the worktree folder isn't checked" k2-daemon "$IT" "$G" \
    "            Rule::Names(&[Repo(\"projectPath\"), Path(\"worktreePath\")])" "            Rule::Names(&[Repo(\"projectPath\")])" \
    "worktree_routes_take_only_workspace_folders"

# ── r2 review (set r2): adopt, agent names, the agent folder in docs,
# Admin-only routes, numbers ──────────────────────────────────────────
bite r2 "adopt takes any file" k2-daemon "$IT" "$G" \
    "        \"/cli/onboarding/adopt\" => Rule::Names(&[Path(\"source\")])," "        \"/cli/onboarding/adopt\" => Rule::Open," \
    "r2_adopt_agent_names_admin_routes_and_numbers"
bite r2 "an agent name may be a path" k2-core lib crates/k2-core/src/workspace/agent_identity.rs \
    "    if is_plain_name(name) {
        name
    } else {
        UNUSABLE_NAME
    }" "    name" \
    "workspace::agent_identity::tests::agent_skill_and_template_names_stay_in_the_workspace"
bite r2 "a work item may be a path" k2-core lib crates/k2-core/src/workspace/reviews.rs \
    "    if !crate::workspace::agent_identity::is_plain_name(&filename) {" "    if false {" \
    "workspace::reviews::tests::agent_complete_takes_one_file_name"
bite r2 "a Member edits the agent folder in docs" k2-daemon lib crates/k2-daemon/src/docs/host.rs \
    "    if r.owner || !is_agent_folder(rel) {" "    if true {" \
    "docs::host::tests::a_member_never_edits_the_agent_folder"
bite r2 "worktree watch and workspace removal are a Member's" k2-daemon "$IT" "$G" \
    "            Rule::Refuse(Category::AdminOnly)" "            Rule::Open" \
    "r2_adopt_agent_names_admin_routes_and_numbers"
bite r2 "a number skips the gate" k2-daemon lib "$G" \
    "            serde_json::Value::Number(n) => Some(n.to_string())," "            serde_json::Value::Number(_) => None," \
    "fs_scope::tests::numbers_are_read_as_text_and_admin_routes_are_refused"

# ── end to end, one per route group ───────────────────────────────────
bite it "read: a Member reads anywhere" k2-daemon "$IT" "$G" \
    "        | \"/cli/fs/stat\" | \"/cli/fs/zip-list\" => Rule::Names(&[Path(\"path\")])," \
    "        | \"/cli/fs/stat\" | \"/cli/fs/zip-list\" => Rule::Open," \
    "member_reads_only_inside_a_workspace"
bite it "write: a Member writes anywhere" k2-daemon "$IT" "$G" \
    "        \"/cli/fs/write-file\" | \"/cli/fs/create\" => Rule::Names(&[Path(\"path\")])," \
    "        \"/cli/fs/write-file\" | \"/cli/fs/create\" => Rule::Open," \
    "member_writes_only_inside_a_workspace"
bite it "move/copy: sources aren't checked" k2-daemon "$IT" "$G" \
    "        \"/cli/fs/copy\" | \"/cli/fs/move\" => Rule::Names(&[Tree(\"sources\"), Path(\"destination\")])," \
    "        \"/cli/fs/copy\" | \"/cli/fs/move\" => Rule::Names(&[Path(\"destination\")])," \
    "member_copies_and_moves_only_inside_a_workspace"
bite it "delete: a Member deletes anywhere" k2-daemon "$IT" "$G" \
    "        \"/cli/fs/delete\" => Rule::Names(&[Path(\"paths\")])," "        \"/cli/fs/delete\" => Rule::Open," \
    "member_deletes_only_inside_a_workspace"
bite it "archive: a zip may land beside the workspace" k2-daemon "$IT" "$G" \
    "        \"/cli/fs/compress\" | \"/cli/fs/extract\" => Rule::Names(&[Path(\"path\"), FolderOf(\"path\")])," \
    "        \"/cli/fs/compress\" | \"/cli/fs/extract\" => Rule::Names(&[Path(\"path\")])," \
    "member_archives_only_inside_a_workspace"
bite it "open-*: a Member opens programs" k2-daemon "$IT" "$G" \
    "        Some(Rule::NeedsAdmin) => Head::Refuse(Category::OpenExternal)," "        Some(Rule::NeedsAdmin) => Head::Pass," \
    "open_routes_need_an_admin_login"
bite it "git: a Member uses any repository" k2-daemon "$IT" "$G" \
    "        | \"/cli/git/notes/send\" => Rule::Names(&[Repo(\"path\")])," "        | \"/cli/git/notes/send\" => Rule::Open," \
    "member_uses_git_only_on_a_repository_inside_a_workspace"
bite it "the home folder as a workspace gives reach" k2-daemon "$IT" "$G" \
    "        reach.roots.retain(|root| !wide.iter().any(|w| w.starts_with(root)));" "        let _ = &wide;" \
    "the_home_folder_as_a_workspace_gives_a_member_no_reach"
bite it "audit: an open-* refusal writes no line" k2-daemon "$IT" "$G" \
    "            if let Some(who) = &who {
                audit(who, path, c);
            }" "" \
    "a_refusal_writes_one_audit_line_without_a_path"
bite it "audit: a path refusal writes no line" k2-daemon "$IT" "$G" \
    "        Err(c) => {
            audit(&who, path, c);" "        Err(c) => {
            let _ = &who;" \
    "a_refusal_writes_one_audit_line_without_a_path"
bite it "the gate never runs" k2-daemon "$IT" crates/k2-daemon/src/routes/dispatcher.rs \
    "    if crate::fs_scope::gate_tcp(" "    if false && crate::fs_scope::gate_tcp(" \
    "member_reads_only_inside_a_workspace"

echo ""
echo "bites: $pass caught, $fail not"
[ "$fail" -eq 0 ]
