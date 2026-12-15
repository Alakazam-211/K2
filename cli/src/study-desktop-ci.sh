_study_page_desktop() {
    cat <<'EOF'
%include cli/text/study/desktop.txt
EOF
}

_study_page_ci_release() {
    cat <<'EOF'
%include cli/text/study/ci-release.txt
EOF
}

_study_page_ci() {
    cat <<'EOF'
%include cli/text/study/ci.txt
EOF
}

_study_page_ci_stats() {
    cat <<'EOF'
%include cli/text/study/ci-stats.txt
EOF
}

_study_page_box_move() {
    cat <<'EOF'
%include cli/text/study/box-move.txt
EOF
}

_study_page_server_move() {
    cat <<'EOF'
%include cli/text/study/server-move.txt
EOF
}

_study_page_sim() {
    cat <<'EOF'
%include cli/text/study/sim.txt
EOF
}


# What only our products have (K5's feed, test releases, the move from K2
# to K5) is its own part of the page (_updates-ours.txt): this shell is
# brand k2's, so it always prints it. The k5 program prints it only in
# brand k2 or k5 (crates/k5-cli/src/pages.rs, OURS_PART), with both
# product names as written.
_study_page_updates() {
    cat <<'EOF'
%include cli/text/study/updates.txt
EOF
    cat <<'EOF'
%include cli/text/study/_updates-ours.txt
EOF
}
