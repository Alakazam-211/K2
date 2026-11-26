# The kit's rustdoc, as a commands file for tools/job.sh, in two parts (KIT_DOC):
#   main  cargo doc -D warnings of the checkout: the workspace, then k2-mpc-base with every
#         test-only feature and the native engine (conformance, differential, test-support,
#         fuzzing, native)
#   cut   the same in the tree tools/public-cut.sh --no-commit leaves, in a shared clone (as
#         tools/tests/public-cut-dryrun.sh makes it): the workspace, then k2-mpc-base with every
#         feature the cut keeps (--all-features; the list printed from the cut's manifest)
# RUSTDOCFLAGS replaces the repo's own rustdocflags, so it carries the untrusted-wire
# acknowledgement (.cargo/config.toml) with -D warnings. A main-line gate runs both parts:
#   KIT_DOC=main sh tools/job.sh tools/tests/kit-doc.sh
#   KIT_DOC=cut sh tools/job.sh tools/tests/kit-doc.sh
case ${KIT_DOC:-} in
  main|cut) ;;
  *) echo "kit-doc: set KIT_DOC=main or KIT_DOC=cut" >&2; return 2 ;;
esac
export RUSTDOCFLAGS="-D warnings --cfg k2_mpc_untrusted_wire_ack"
H=$(git rev-parse HEAD)
if [ "$KIT_DOC" = main ]; then
  timed doc_workspace cargo doc -q --no-deps --locked --workspace
else
  G=$(git rev-parse --path-format=absolute --git-common-dir)
  D=$(mktemp -d)
  timed clone sh -c "export HOME='$D'; git config --global --add safe.directory '*' && git config --global user.name cut \
    && git config --global user.email cut@example.invalid && git clone -q --shared --no-checkout '$G' '$D/c' \
    && git -C '$D/c' checkout -q --detach $H"
  timed public_cut_no_commit sh -c "export HOME='$D'; cd '$D/c' && sh tools/public-cut.sh --no-commit > '$D/cut.log' 2>&1 || { tail -20 '$D/cut.log'; exit 1; }"
  KEPT=$(awk '/^\[features\]/{f=1;next} /^\[/{f=0} f && /^[a-z0-9_-]+ *=/{sub(/ *=.*/,""); printf "%s ", $0}' "$D/c/crates/base/Cargo.toml")
  if [ -n "$KEPT" ]; then echo "=== cut features kept: $KEPT"; else echo "=== cut features kept: none (the cut's crates/base/Cargo.toml has no [features] entries)"; fi
  timed cut_doc_workspace sh -c "cd '$D/c' && cargo doc -q --no-deps --locked --workspace"
  timed cut_doc_features sh -c "cd '$D/c' && cargo doc -q --no-deps --locked -p k2-mpc-base --all-features"
  rm -rf "$D"
fi
if [ "$RC" -eq 0 ]; then echo "=== RESULT doc $KIT_DOC: GREEN at $H"; else echo "=== RESULT doc $KIT_DOC: RED (rc $RC) at $H"; fi
