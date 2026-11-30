# ── The move to K5: `k2 study k5-move` (the bridge release) ──────────
# `k2 study k5-move` (cli/text/bridge/k5-move.txt) is a topic while the
# bridge's page is on: the default below (on in the bridge release), or
# K2_K5_BRIDGE_NOTICES=1 in the environment (the rigs, in a build that has
# it off). On, it is in the list (after the last topic), the usage and the
# JSON. Off, `k2 study` prints exactly what it printed before: the list,
# the usage, the JSON and the unknown-topic error. The page is not under
# cli/text/study, so the k5 binary doesn't answer it itself and falls
# through to here; the k5 binary of a build that serves the handover
# (brand k2, cfg(k2_bridge_serve)) prints the same list, usage and JSON
# lines itself (crates/k5-cli/src/pages.rs, BRIDGE_*).
#
# Moved out of the page for the bridge (PRD bridge 20.3): what the page
# said about a workspace's .k2/ becoming .k5/ (the agent files moving with
# the folder, workspace paths that spell neither, and the .k2 link notice
# with workspace unlink-k2). The workspace folder does not move in the
# switch; those parts go on the 0.47.x page with the workspace move (L5).

_K5_BRIDGE_NOTICES_DEFAULT=1

_k5_bridge_on() {
    [ "$_K5_BRIDGE_NOTICES_DEFAULT" = 1 ] || [ "${K2_K5_BRIDGE_NOTICES:-}" = 1 ]
}

_study_page_k5_move() {
    cat <<'EOF'
%include cli/text/bridge/k5-move.txt
EOF
}
