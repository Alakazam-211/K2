# A public cut's lint at a pre-cut commit, as a commands file for tools/job.sh: the cut tree as
# tools/public-cut.sh --no-commit leaves it, in a shared clone of the checkout's repository (as
# tools/tests/public-cut-dryrun.sh makes it), then one of two parts there (CUT_LINT):
#   fmt     cargo fmt --check of the kit's crates, as the cut gate's lint part runs it
#   clippy  cargo clippy -D warnings (--locked, every target): the default features (the
#           kit's tests already build it with the features its own dev-dependency names), every
#           feature the cut keeps (--all-features; the list is printed from the cut's manifest,
#           and a cut that keeps none says so), and the undo spec's mutants
# CUT_LINT_PLANT=feature-gated-lint (the part's own check that it bites): after the cut, a
# function behind `planted-device-bugs` (a feature no default or test build turns on) with a
# clippy finding, in place before both clippy runs: cut_clippy (the feature off) stays green
# and cut_clippy_features fails.
# The cut removes native-only items, fields and statements; what it leaves must be rustfmt's
# and clippy's form too. A main-line gate runs both parts (the cut gate lints only the cut it
# was given, after the release is cut):
#   CUT_LINT=fmt sh tools/job.sh tools/tests/public-cut-lint.sh
#   CUT_LINT=clippy sh tools/job.sh tools/tests/public-cut-lint.sh
case ${CUT_LINT:-} in
  fmt|clippy) ;;
  *) echo "public-cut-lint: set CUT_LINT=fmt or CUT_LINT=clippy" >&2; return 2 ;;
esac
H=$(git rev-parse HEAD)
G=$(git rev-parse --path-format=absolute --git-common-dir)
D=$(mktemp -d)
timed clone sh -c "export HOME='$D'; git config --global --add safe.directory '*' && git config --global user.name cut \
  && git config --global user.email cut@example.invalid && git clone -q --shared --no-checkout '$G' '$D/c' \
  && git -C '$D/c' checkout -q --detach $H"
timed public_cut_no_commit sh -c "export HOME='$D'; cd '$D/c' && sh tools/public-cut.sh --no-commit > '$D/cut.log' 2>&1 || { tail -20 '$D/cut.log'; exit 1; }"
if [ "$CUT_LINT" = fmt ]; then
  timed cut_fmt sh -c "cd '$D/c' && cargo fmt -p k2-mpc-base -p k2-mpc-spec-undo -- --check"
else
  KEPT=$(awk '/^\[features\]/{f=1;next} /^\[/{f=0} f && /^[a-z0-9_-]+ *=/{sub(/ *=.*/,""); printf "%s ", $0}' "$D/c/crates/base/Cargo.toml")
  if [ -n "$KEPT" ]; then echo "=== cut features kept: $KEPT"; else echo "=== cut features kept: none (the cut's crates/base/Cargo.toml has no [features] entries)"; fi
  if [ "${CUT_LINT_PLANT:-}" = feature-gated-lint ]; then
    printf '\n/// A planted clippy finding behind a kept feature (CUT_LINT_PLANT).\n#[cfg(feature = "planted-device-bugs")]\npub fn cut_lint_plant(v: &[u8]) -> bool {\n    v.len() == 0\n}\n' >> "$D/c/crates/base/src/lib.rs"
    echo "=== plant: feature-gated-lint (crates/base/src/lib.rs, behind planted-device-bugs)"
  fi
  timed cut_clippy sh -c "cd '$D/c' && cargo clippy --locked -p k2-mpc-base -p k2-mpc-spec-undo --all-targets -- -D warnings"
  timed cut_clippy_features sh -c "cd '$D/c' && cargo clippy --locked -p k2-mpc-base --all-targets --all-features -- -D warnings"
  timed cut_clippy_mutants sh -c "cd '$D/c' && cargo clippy --locked -p k2-mpc-spec-undo --all-targets --features mutants -- -D warnings"
fi
rm -rf "$D"
if [ "$RC" -eq 0 ]; then echo "=== RESULT cut $CUT_LINT: GREEN at $H"; else echo "=== RESULT cut $CUT_LINT: RED (rc $RC) at $H"; fi
