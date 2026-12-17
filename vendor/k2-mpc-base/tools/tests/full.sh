# The workspace's tests, in parts (PART picks one), each a job of a few minutes. A part runs
# in a checkout of the repo shipped by the runner (tools/README.md, "Test jobs"):
#   k2 compute run <node> --repo <repo> [--sha REV] --needs rust@stable,cargo-nextest \
#     --cpus 4 --mem 8G --env PART=base-a1 -- sh tools/job.sh tools/tests/full.sh
# (the fallback, tools/test-bundle.sh, ships only what tools/tests/full-paths.sh lists for the
# part). Debug builds, as CI runs them (with the workspace's dev profile: tools/README.md,
# "Build settings"). fmt and clippy run as the `lint` part (a --repo job; the licence check
# stays in scripts/check.sh).
#   base-a1      the kit: unit tests and doctests
#   base-a2      the kit: every other integration test but tier 0's, base-c's, base-d's and errors' (client_vectors among them)
#   evidence     the evidence tools' self-test and check (tools/evidence/, mpc-tools evidence; the
#                check not in a public cut, which has no run records),
#                tools/check-private.sh (with its self-test), tools/check-windows-names.sh (with its self-test), the tag line check's self-test, the
#                engine-features check (cargo tree, no build; not in a public cut) on what the
#                part ships, tools/check-targets.sh (every test target, test-only feature and
#                #[ignore] accounted for in tools/targets.txt, each part named there checked to
#                run it; text only) with its self-test, and tools/oss-check.sh with its
#                self-test (both licence files, "MIT OR Apache-2.0" on our crates and
#                package.json files), and the self-test of the pack template's carrier-row
#                check (scripts/pack-checks/carrier-row.sh)
#   base-c       the kit: soak (CI variant), edit_paths, edit_cost, history, presence, sessions, roster, app_view, overflow
#   base-d       the kit: disk, if_version, blame, blame_incremental (blame_cost is ignored: a
#                measurement), and position_index with its planted engine bugs (v0.9.7)
#   errors       the kit: error_ids (the registry snapshot, explain goldens, ERRORS.md, the walk), tools_session, pack_verbs, and the mpc example
#   base-b       the kit: tier 0's integration tests (tier0, tier0_large, tier0_verbs, tier0_outside, tier0_base, tier0_batch, tier0_floor, tier0_revert, tier0_holds_write, promote, demote), the parity harnesses (parity, parity_blob, parity_grid) and erasure
#   spec-undo    the undo spec suite, its mutant tests included
#   wire-guard   the untrusted-wire build guard (tools/tests/wire-guard.sh), and the native
#                engine's absence without its feature
#   native       the kit with the native engine (feature `native`): its unit tests and
#                clippy -D warnings with the feature on (on the kit's own tree, the conformance
#                part runs its column)
#   lint         fmt --check and clippy -D warnings of the kit's crates (scripts/check.sh's),
#                and of the tools binary (tools/mpc-tools, its own workspace)
#   tools        the tools binary's tests (tools/mpc-tools): its unit tests, and each port's
#                pin table against the old tool's outputs (tools/README.md, "mpc-tools")
#   plants       each test-only plant alone over the suite whose rows must catch it, after a
#                control of that suite with no plant (tools/tests/plants.sh): CAUGHT only when
#                exactly the named rows fail, each at its own assertion
#   native-tests every integration test of the kit (base-a2's) with the native engine
#                (feature `native`), so the native legs in them run, and the native part's lib
#                suite and clippy
# Tests run under cargo-nextest when the node has it (`--needs cargo-nextest`; its settings in
# .config/nextest.toml: no retries, every failure reported), else under cargo test; NEXTEST=0
# forces cargo test. nextest runs no doctests, so base-a1 runs them with cargo test. The build
# step is `cargo test --no-run` either way (nextest builds the same artifacts).
settings PART NEXTEST=1
if [ "${NEXTEST:-1}" != 0 ] && cargo nextest --version >/dev/null 2>&1; then
  echo "tests: $(cargo nextest --version | head -1)"
  tests() { cargo nextest run "$@"; }
else
  echo "tests: cargo test"; NEXTEST=0
  tests() { cargo test "$@"; }
fi
# the grouped-commit kill row (crates/base/src/session/grouped_commit_tests.rs): 50 kills at
# seeded points in a gate (the row's own default is 10)
export K2MB_GROUPED_KILLS=${K2MB_GROUPED_KILLS:-50}
case ${PART:?PART: base-a1, base-a2, base-b, base-c, base-d, errors, spec-undo, wire-guard, native, plants, lint, tools or evidence} in
  base-a1) timed build cargo test -p k2-mpc-base --lib --no-run
          timed base_a1 tests -p k2-mpc-base --lib
          timed doctests cargo test -p k2-mpc-base --doc ;;
  # every integration test the part shipped (full-paths.sh base-a2 picks them); the kit
  # travels without its unit-test modules, so never --lib here
  base-a2) A2=$(for f in crates/base/tests/*.rs; do printf ' --test %s' "$(basename "$f" .rs)"; done)
          timed build cargo test -p k2-mpc-base $A2 --no-run
          timed base_a2 tests -p k2-mpc-base $A2 ;;
  evidence) timed evidence_selftest sh tools/evidence/test.sh
          timed private_selftest sh tools/test-check-private.sh
          timed private sh tools/check-private.sh .
          timed windows_names_selftest sh tools/test-windows-names.sh
          timed windows_names sh tools/check-windows-names.sh .
          # the public cut's tag line check (tools/check-tag-line.sh), self-test: plants in a temporary repo
          timed tag_line_selftest sh tools/test-check-tag-line.sh
          # every test target, test-only feature and #[ignore] accounted for (tools/targets.txt)
          timed targets sh tools/check-targets.sh .
          timed targets_selftest sh tools/test-check-targets.sh
          timed oss_selftest sh tools/test-oss-check.sh
          timed oss sh tools/oss-check.sh .
          # the pack template's carrier-row check (scripts/pack-checks/carrier-row.sh), self-test
          timed carrier_row_selftest sh tools/test-carrier-row.sh
          ;;
  base-b) timed build cargo test -p k2-mpc-base --test tier0 --test tier0_large --test tier0_verbs --test tier0_outside --test tier0_base --test tier0_batch --test tier0_floor --test tier0_revert --test tier0_holds_write --test promote --test demote --test parity --test parity_blob --test parity_grid --test erasure --test live_edit --no-run
          timed base_b tests -p k2-mpc-base --test tier0 --test tier0_large --test tier0_verbs --test tier0_outside --test tier0_base --test tier0_batch --test tier0_floor --test tier0_revert --test tier0_holds_write --test promote --test demote --test parity --test parity_blob --test parity_grid --test erasure --test live_edit ;;
  base-c) timed build cargo test -p k2-mpc-base --test soak --test edit_paths --test edit_cost --test history --test presence --test sessions --test roster --test app_view --test overflow --no-run
          timed base_c tests -p k2-mpc-base --test soak --test edit_paths --test edit_cost --test history --test presence --test sessions --test roster --test app_view --test overflow ;;
  base-d) timed build cargo test -p k2-mpc-base --test disk --test if_version --test blame --test blame_incremental --test blame_cost --no-run
          timed base_d tests -p k2-mpc-base --test disk --test if_version --test blame --test blame_incremental --test blame_cost
          timed position_index tests -p k2-mpc-base --features planted-position-bugs --test position_index ;;
  errors) timed build cargo test -p k2-mpc-base --test error_ids --test tools_session --test pack_verbs --no-run
          timed errors tests -p k2-mpc-base --test error_ids --test tools_session --test pack_verbs
          timed example cargo build -p k2-mpc-base --example mpc ;;
  # the mutant tests, each required by name (tools/job.sh `passed`): every mutant fails its
  # rule, the oracle passes at each mutant's bound, and the harness's own checks
  spec-undo) timed build cargo test -p k2-mpc-spec-undo --no-run
          timed spec_undo tests -p k2-mpc-spec-undo
          # the skipped set is exactly the four #[ignore]d large trace runs and the two one-trace
          # replays run by name (tools/README.md, "One trace, by name"), by name
          timed spec_undo_ignored ignored_exactly "trace_equivalence_large d1_traces_large group_trace_equivalence_large
            end_break_trace_class_large replay_one grid_trace_one" cargo test -p k2-mpc-spec-undo --tests -- --list --ignored
          M="the_oracle_passes_at_the_tiny_bound the_oracle_passes_at_the_restart_bound the_oracle_passes_at_the_provenance_bound
            the_oracle_passes_at_the_no_o4a_bound the_oracle_passes_at_the_revert_bound the_oracle_passes_at_the_restorations_bound
            no_taint_fails_u9 partial_hides_taint_fails_u15 redo_retries_skipped_fails_u17
            o5_every_window_end_fails_o5 o5_region_base_fails_o5 skip_u19_fails_u19 rediff_fails_own_only restart_single_taint_fails_rt
            provenance_ignored_fails_i1 no_o4a_fails_i1 refused_revert_applies_fails_u13 redo_rewrites_window_fails_own_only_through_redo
            revert_rewrites_window_fails_own_only_through_revert i1_per_request_fails_i1_at_an_intermediate_step
            o5_every_window_end_fails_o5doc o5_region_base_fails_o5doc redo_retries_skipped_fails_u17doc
            every_mutant_has_its_test no_o4a_fails_i1_in_mid_text
            an_oracle_panic_ends_every_enumerator_mode_as_a_violation d1_mutants_are_caught_by_the_traces"
          if [ "$NEXTEST" = 0 ]; then timed mutants passed "$M" tests -p k2-mpc-spec-undo --features mutants --test mutants
          else timed mutants passed "$M" cargo nextest run --profile mutants -p k2-mpc-spec-undo --features mutants --test mutants; fi ;;
  wire-guard) . tools/tests/wire-guard.sh
    ;;
  native) timed build cargo test -p k2-mpc-base --features native --lib --no-run
          timed native tests -p k2-mpc-base --features native --lib
          timed clippy_native lint cargo clippy -p k2-mpc-base --features native --all-targets -- -D warnings ;;
  # base-a2's integration tests with the native engine: the native legs in them run
  native-tests) A2=$(for f in crates/base/tests/*.rs; do printf ' --test %s' "$(basename "$f" .rs)"; done)
          timed build cargo test -p k2-mpc-base --features native $A2 --no-run
          timed native_tests tests -p k2-mpc-base --features native $A2
          # the kit's lib with the native engine (the native part's), so the kit gate runs it too
          timed build_native_lib cargo test -p k2-mpc-base --features native --lib --no-run
          timed native_lib tests -p k2-mpc-base --features native --lib
          timed clippy_native lint cargo clippy -p k2-mpc-base --features native --all-targets -- -D warnings
          ;;
  # each plant alone, after a control of its suite (tools/tests/plants.sh): ROWS are the rows
  # the plant must fail, AT and MSG where and how each fails (its own assertion)
  plants) . tools/tests/plants.sh
          # the harness's own cases first (canned logs, no build): a wrong verdict fails the part
          timed plants_selftest plants_selftest
          # planted-device-bugs: every connection of a person shows the most active one's caret
          # ("first connection only"), so the rows of tests/roster.rs that read each device's
          # caret fail (a consumer ignoring `client` reads the person's caret, which the plant
          # leaves as it is)
          timed control_roster control roster -- tests -p k2-mpc-base --test roster
          timed plant_device_first_connection plant device-first-connection \
            'k2-mpc-base::roster/two_connections_of_one_pid_each_get_their_own_device_caret
             k2-mpc-base::roster/a_caret_move_on_connection_2_emits_its_client' \
            crates/base/tests/roster.rs '' -- tests -p k2-mpc-base --features planted-device-bugs --test roster
          # the host's release after a native cut (MPC_BETA_PLANT, the kit's lib with the native
          # engine): the kit's own release instead of the host's fails the two host rows at their
          # call counts, the unload row, and the write-back tick's release row (v0.24) at its
          # host's-release assert; an unload's (and a host's close's) cut releasing nothing fails the unload
          # and close host rows and the default row at their unload asserts
          timed control_host_release control host-release -- tests -p k2-mpc-base --features native --lib release
          timed plant_host_release_skipped plant host-release-skipped \
            'k2-mpc-base/session::native_beta_tests::a_host_release_runs_once_per_queued_cut
             k2-mpc-base/session::native_beta_tests::a_host_release_runs_after_an_unloads_cut
             k2-mpc-base/session::native_beta_tests::a_host_release_runs_after_a_hosts_close_cut
             k2-mpc-base/session::release_tests::a_write_back_tick_releases_once_per_interval' \
            crates/base/src/session/ "the host's release" MPC_BETA_PLANT=host-release-skipped \
            -- tests -p k2-mpc-base --features native --lib release
          timed plant_unload_release_skipped plant unload-release-skipped \
            'k2-mpc-base/session::native_beta_tests::a_host_release_runs_after_an_unloads_cut
             k2-mpc-base/session::native_beta_tests::a_host_release_runs_after_a_hosts_close_cut
             k2-mpc-base/session::native_beta_tests::the_kits_own_release_runs_after_both_cuts_by_default' \
            crates/base/src/session/native_beta_tests.rs "after the unload's cut" MPC_BETA_PLANT=unload-release-skipped \
            -- tests -p k2-mpc-base --features native --lib release
          # the text-only disk replica (v0.23, MPC_BETA_PLANT, the kit's lib): the synced state
          # an outside save the doc doesn't hold is stored on, made from the replica's texts on
          # fresh elements instead of decoded from the store (stale texts where the decoded state
          # was needed), fails both rows that compare it with the decoded replica's, at the
          # stored state's comparison
          timed control_text_replica control text-replica -- tests -p k2-mpc-base --lib writeback_diff_tests
          timed plant_text_replica_state plant yrs-replica-state-from-texts \
            'k2-mpc-base/session::writeback_diff_tests::the_text_replica_matches_the_decoded_replica
             k2-mpc-base/session::writeback_diff_tests::an_outside_save_the_doc_doesnt_hold_stores_what_the_decoded_replica_stored' \
            crates/base/src/session/writeback_diff_tests.rs "the stored synced states" MPC_BETA_PLANT=yrs-replica-state-from-texts \
            -- tests -p k2-mpc-base --lib text_replica_matches an_outside_save_the_doc_doesnt_hold
          # the release after a write-back tick (v0.24, MPC_BETA_PLANT, the kit's lib): a writing
          # tick that releases nothing fails the interval row at its first release assert and the
          # default row at its kit's-own assert
          timed control_write_release control write-release -- tests -p k2-mpc-base --lib release_tests
          timed plant_write_release_skipped plant write-release-skipped \
            'k2-mpc-base/session::release_tests::a_write_back_tick_releases_once_per_interval
             k2-mpc-base/session::release_tests::the_release_after_a_write_is_off_at_zero_and_the_kits_own_by_default' \
            crates/base/src/session/release_tests.rs "release" MPC_BETA_PLANT=write-release-skipped \
            -- tests -p k2-mpc-base --lib release_tests
          # the undo history at its real size (v0.24, MPC_BETA_PLANT, the kit's lib): a batch kept
          # as built (spare slots) fails the slot row at its slot assert
          timed control_undo_budget control undo-budget -- tests -p k2-mpc-base --lib undo_budget_tests
          timed plant_undo_batch_unshrunk plant undo-batch-unshrunk \
            'k2-mpc-base/session::undo_budget_tests::a_kept_batch_holds_only_what_it_needs' \
            crates/base/src/session/undo_budget_tests.rs "in one slot" MPC_BETA_PLANT=undo-batch-unshrunk \
            -- tests -p k2-mpc-base --lib undo_budget_tests
          # a redo right after its own undo (undo spec v1.20, U17's run; MPC_BETA_PLANT, the kit's
          # lib with the native engine, both columns): the run's regions never read fails the
          # mid-text and typing-order rows at a redo's assert and the end-of-doc row at its text's
          # (the second line comes back swapped); not read only where the carried region ends at
          # the doc's end fails the end-of-doc row alone, at its text's
          timed control_redo_run control redo-run -- tests -p k2-mpc-base --features native --lib redo_run_tests
          timed plant_redo_run_ignored plant redo-run-ignored \
            'k2-mpc-base/session::redo_run_tests::a_redo_right_after_its_own_undo_applies
             k2-mpc-base/session::redo_run_tests::every_typing_order_redoes_what_it_undid
             k2-mpc-base/session::redo_run_tests::at_the_end_each_line_comes_back_in_its_place | crates/base/src/session/redo_run_tests.rs | the text is back as typed' \
            crates/base/src/session/redo_run_tests.rs "right after its own undo, applies" MPC_BETA_PLANT=redo-run-ignored \
            -- tests -p k2-mpc-base --features native --lib redo_run_tests
          timed plant_redo_run_ignored_at_the_end plant redo-run-ignored-at-the-end \
            'k2-mpc-base/session::redo_run_tests::at_the_end_each_line_comes_back_in_its_place' \
            crates/base/src/session/redo_run_tests.rs "the text is back as typed" MPC_BETA_PLANT=redo-run-ignored-at-the-end \
            -- tests -p k2-mpc-base --features native --lib redo_run_tests
          # the run ends at any other change (undo spec v1.20; MPC_BETA_PLANT, the kit's lib and
          # the oracle's unit tests, one plant name): kept through another person's edit, the
          # kit's and the oracle's rows of a change between the undo and the redo fail at their
          # conflict assert, and the oracle's row of another person's text inside the run's window
          # at the oracle's own run check
          timed control_redo_run_oracle control redo-run-oracle -- tests -p k2-mpc-spec-undo --lib model::tests
          timed plant_run_not_ended_kit plant run-not-ended-by-a-change \
            'k2-mpc-base/session::redo_run_tests::anything_else_between_keeps_the_rules_before_the_run' \
            crates/base/src/session/redo_run_tests.rs "the redo conflicts where the step put back before it stands" MPC_BETA_PLANT=run-not-ended-by-a-change \
            -- tests -p k2-mpc-base --features native --lib redo_run_tests
          timed plant_run_not_ended_oracle plant run-not-ended-by-a-change \
            'k2-mpc-spec-undo/model::tests::anything_else_between_keeps_the_rules_before_the_run
             k2-mpc-spec-undo/model::tests::another_persons_text_inside_a_runs_window_ends_the_run | crates/spec-undo/src/model/mod.rs | a run'"'"'s window is as its undo left it' \
            crates/spec-undo/src/model/tests.rs "the redo conflicts where the step put back before it stands" MPC_BETA_PLANT=run-not-ended-by-a-change \
            -- tests -p k2-mpc-spec-undo --lib model::tests
          # the write locks' bounded order (MPC_BETA_PLANT, the kit's lib): the session lock taken
          # as it comes free, whoever is first, and a person's call in the agents' lane each fail
          # the overtake row at its scripted overtake assert (a person's call waiting without
          # running while 30 agents go in turn: forced, never by luck of scheduling; MSG is that
          # assert's own text, so a catch by the flood after it would be a FINDING); the timed
          # typist rows and the store rows are left out of these runs
          timed control_fair_lock control fair-lock -- tests -p k2-mpc-base --lib fair_lock_tests::overtakes_a_person_behind_31_agents_at_most
          timed plant_session_lock_barging plant session-lock-barging \
            'k2-mpc-base/session::fair_lock_tests::overtakes_a_person_behind_31_agents_at_most_once_each' \
            crates/base/src/session/fair_lock_tests.rs "waited without running was overtaken" MPC_BETA_PLANT=session-lock-barging \
            -- tests -p k2-mpc-base --lib fair_lock_tests::overtakes_a_person_behind_31_agents_at_most
          timed plant_fair_lane_skipped plant fair-lane-skipped \
            'k2-mpc-base/session::fair_lock_tests::overtakes_a_person_behind_31_agents_at_most_once_each' \
            crates/base/src/session/fair_lock_tests.rs "waited without running was overtaken" MPC_BETA_PLANT=fair-lane-skipped \
            -- tests -p k2-mpc-base --lib fair_lock_tests::overtakes_a_person_behind_31_agents_at_most
          # the store's writer turn (MPC_BETA_PLANT, the kit's lib): the turn skipped (the store
          # library's own writer lock lets in whoever is first) fails the 31-docs row at its
          # scripted overtake assert (forced, as above)
          timed control_store_turn control store-turn -- tests -p k2-mpc-base --lib fair_lock_tests::overtakes_a_person_behind_31_agents_on_31
          timed plant_store_gate_barging plant store-gate-barging \
            'k2-mpc-base/session::fair_lock_tests::overtakes_a_person_behind_31_agents_on_31_other_docs' \
            crates/base/src/session/fair_lock_tests.rs "waited without running was overtaken" MPC_BETA_PLANT=store-gate-barging \
            -- tests -p k2-mpc-base --lib fair_lock_tests::overtakes_a_person_behind_31_agents_on_31
          # the session-owned texts (v0.24, MPC_BETA_PLANT, the kit's lib): an edit planned on a
          # stale copy of the session's text fails the lockstep against the engine's cache at
          # its first comparison
          timed control_owned_texts control owned-texts -- tests -p k2-mpc-base --lib owned_texts
          timed plant_session_text_stale plant session-text-stale \
            'k2-mpc-base/session::writeback_diff_tests::the_session_owned_texts_match_the_engines_cache' \
            crates/base/src/session/writeback_diff_tests.rs "differ" MPC_BETA_PLANT=session-text-stale \
            -- tests -p k2-mpc-base --lib owned_texts
          # the shared texts (v0.24, MPC_BETA_PLANT, the kit's lib): an edit of a shared live
          # text that reaches its other holders (the disk replica's, the read bases') fails the
          # rows that check those holders after sharing, each at its own assertion
          timed control_shared_texts control shared-texts -- tests -p k2-mpc-base --lib shared_texts
          timed plant_shared_text_written_in_place plant shared-text-written-in-place \
            'k2-mpc-base/session::writeback_diff_tests::shared_texts_are_one_allocation_until_an_edit
             k2-mpc-base/session::writeback_diff_tests::an_edit_after_shared_texts_leaves_the_replica_and_read_base_as_they_were
             k2-mpc-base/session::writeback_diff_tests::outside_saves_after_shared_texts_match_the_decoded_replica' \
            crates/base/src/session/writeback_diff_tests.rs "after sharing" MPC_BETA_PLANT=shared-text-written-in-place \
            -- tests -p k2-mpc-base --lib shared_texts
          # the store's plants (MPC_STORE_PLANT, test builds of the kit's lib): the cache size not
          # applied (the store library's default, 1 GiB) fails the cache rows that read the
          # library's evictions, each at its own assertion; the open with a wait letting the
          # store it found free go before opening it again fails the race row
          timed control_store_cache control store-cache -- tests -p k2-mpc-base --lib store::cache_tests
          timed plant_store_cache_ignored plant store-cache-ignored \
            'k2-mpc-base/store::cache_tests::the_cache_size_is_applied
             k2-mpc-base/store::cache_tests::a_rewrite_keeps_the_cache_size
             k2-mpc-base/store::cache_tests::an_open_with_a_wait_applies_the_cache_size' \
            crates/base/src/store/cache_tests.rs '(evictions 0)' MPC_STORE_PLANT=store-cache-ignored \
            -- tests -p k2-mpc-base --lib store::cache_tests
          # a change's author kind not written with it (MPC_STORE_PLANT, the kit's lib, with the
          # session's switch for recording kinds on): the three rows that read recorded kinds fail,
          # each at its "recorded kind" assert
          timed control_author_kinds control author-kinds -- tests -p k2-mpc-base --lib author_kind
          timed plant_kind_not_recorded plant kind-not-recorded \
            'k2-mpc-base/session::author_kind_tests::every_change_has_its_author_kind
             k2-mpc-base/session::author_kind_tests::a_store_keeps_its_author_kinds_through_purge_erasure_and_rewrite
             k2-mpc-base/session::author_kind_tests::a_demotion_carries_the_author_kinds' \
            crates/base/src/session/author_kind_tests.rs 'recorded kind' MPC_STORE_PLANT=kind-not-recorded \
            -- tests -p k2-mpc-base --lib author_kind
          # the person-writer row's retired bit (MPC_BETA_PLANT, the kit's lib): written without it,
          # the codec row fails at its retired round trip (the previous release's side of the same
          # plant is tools/n1/n1.sh node-retired's)
          timed control_store_rows control store-rows -- tests -p k2-mpc-base --lib store::tests
          timed plant_retired_bit_dropped plant retired-bit-dropped \
            'k2-mpc-base/store::tests::person_writer_rows' \
            crates/base/src/store/tests.rs 'a retired row keeps the rest of its row' MPC_BETA_PLANT=retired-bit-dropped \
            -- tests -p k2-mpc-base --lib -E 'test(=store::tests::person_writer_rows)'
          # a log entry of another engine than its doc's (MPC_BETA_PLANT, the kit's lib): the
          # store's check skipped (any entry logged, as before) fails the row of every log write
          # at its first refusal, the append's
          timed plant_append_engine_check_skipped plant append-engine-check-skipped \
            'k2-mpc-base/store::tests::an_entry_of_another_engine_is_refused_at_every_log_write' \
            crates/base/src/store/tests.rs 'appended to a Yrs doc is refused' MPC_BETA_PLANT=append-engine-check-skipped \
            -- tests -p k2-mpc-base --lib -E 'test(=store::tests::an_entry_of_another_engine_is_refused_at_every_log_write)'
          # an engine stamp of the other entry engine over a doc's rows (MPC_BETA_PLANT, the
          # kit's lib): the store's check skipped (any restamp written, as before) fails the
          # restamp row at its first refusal, put_meta's
          timed plant_restamp_engine_check_skipped plant restamp-engine-check-skipped \
            'k2-mpc-base/store::tests::an_engine_restamp_under_a_log_is_refused' \
            crates/base/src/store/tests.rs "a native stamp over a Yrs doc's log is refused" MPC_BETA_PLANT=restamp-engine-check-skipped \
            -- tests -p k2-mpc-base --lib -E 'test(=store::tests::an_engine_restamp_under_a_log_is_refused)'
          timed control_store_lock control store-lock -- tests -p k2-mpc-base --lib store::lock_tests
          timed plant_retry_probe_then_open plant retry-probe-then-open \
            'k2-mpc-base/store::lock_tests::an_open_with_a_wait_keeps_the_store_it_found_free' \
            crates/base/src/store/lock_tests.rs 'the open with a wait opens' MPC_STORE_PLANT=retry-probe-then-open \
            -- tests -p k2-mpc-base --lib store::lock_tests
          # native writer reuse (MPC_BETA_PLANT, the kit's lib with the native engine): a copied
          # or restored store that keeps its incarnation and its reusable writers fails the three
          # restore rows of session/native_writer_seq_tests.rs at their seq asserts, its name row
          # at the fresh-writer assert, and session/native_writer_tests.rs's rotation row at the
          # copy cell
          timed control_native_writers control native-writers -- tests -p k2-mpc-base --features native --lib session::native_writer
          timed plant_no_rotation_on_restore plant no-rotation-on-restore \
            'k2-mpc-base/session::native_writer_seq_tests::a_store_device_writer_after_a_copy_move_or_restore_takes_only_new_seqs
             k2-mpc-base/session::native_writer_seq_tests::an_agent_writer_after_a_copy_move_or_restore_takes_only_new_seqs
             k2-mpc-base/session::native_writer_seq_tests::a_host_device_writer_after_a_copy_move_or_restore_takes_only_new_seqs
             k2-mpc-base/session::native_writer_seq_tests::a_rotated_writer_is_fresh_and_keeps_its_name
             k2-mpc-base/session::native_writer_tests::a_copied_or_restored_store_rotates_its_writers' \
            crates/base/src/session/ 'row' MPC_BETA_PLANT=no-rotation-on-restore \
            -- tests -p k2-mpc-base --features native --lib session::native_writer
          # a rewrite that leaves the first blob_verbs row out (MPC_STORE_PLANT, the kit's lib)
          # fails the row that holds every blob_verbs row to its bytes, at that row's assert
          timed control_store_verbs control store-verbs -- tests -p k2-mpc-base --lib store::verbs::tests
          timed plant_rewrite_drops_blob_verbs_row plant rewrite-drops-blob-verbs-row \
            'k2-mpc-base/store::verbs::tests::a_rewrite_keeps_every_blob_verbs_row_byte_for_byte' \
            crates/base/src/store/verbs.rs 'byte for byte' MPC_STORE_PLANT=rewrite-drops-blob-verbs-row \
            -- tests -p k2-mpc-base --lib store::verbs::tests
          # switching a doc's engine, the store's half (MPC_BETA_PLANT, the kit's lib): each plant
          # alone fails the rows of store/engine_switch_tests.rs named, each at a row assert (its
          # message holds "row:"): a split switch at the rows after each interruption, a switch
          # reported before durable at the power cut, a changed row at the read-back, nothing
          # parked at the restore (and every row that needs the parked rows), a confirm that keeps
          # the copy at its parked rows (and the erasure, the last-table and the E195 rows), a second switch
          # let through, the table off the sweep, a split revert, and an erasure that keeps the copy
          timed control_engine_switch_store control engine-switch-store -- tests -p k2-mpc-base --lib store::engine_switch_tests
          timed plant_switch_split_commit plant switch-split-commit \
            'k2-mpc-base/store::engine_switch_tests::switch_commit_is_one_transaction' \
            crates/base/src/store/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=switch-split-commit \
            -- tests -p k2-mpc-base --lib store::engine_switch_tests
          timed plant_switch_no_barrier plant switch-no-barrier \
            'k2-mpc-base/store::engine_switch_tests::switch_power_loss' \
            crates/base/src/store/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=switch-no-barrier \
            -- tests -p k2-mpc-base --lib store::engine_switch_tests
          timed plant_switch_writes_rebuilt_rows plant switch-writes-rebuilt-rows \
            'k2-mpc-base/store::engine_switch_tests::switch_read_back_catches_rebuilt_rows' \
            crates/base/src/store/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=switch-writes-rebuilt-rows \
            -- tests -p k2-mpc-base --lib store::engine_switch_tests
          timed plant_switch_drops_old_copy plant switch-drops-old-copy \
            'k2-mpc-base/store::engine_switch_tests::switch_restore_raw_is_byte_equal
             k2-mpc-base/store::engine_switch_tests::switch_confirm_drops_the_old_copy
             k2-mpc-base/store::engine_switch_tests::delete_while_pending
             k2-mpc-base/store::engine_switch_tests::switch_revert_writes_the_carry' \
            crates/base/src/store/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=switch-drops-old-copy \
            -- tests -p k2-mpc-base --lib store::engine_switch_tests
          timed plant_confirm_keeps_old_copy plant confirm-keeps-old-copy \
            'k2-mpc-base/store::engine_switch_tests::switch_confirm_drops_the_old_copy
             k2-mpc-base/store::engine_switch_tests::erasure_while_pending_confirms_first
             k2-mpc-base/store::engine_switch_tests::delete_while_pending
             k2-mpc-base/store::engine_switch_tests::switch_restore_needs_the_engine_e195' \
            crates/base/src/store/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=confirm-keeps-old-copy \
            -- tests -p k2-mpc-base --lib store::engine_switch_tests
          timed plant_pending_unchecked plant pending-unchecked \
            'k2-mpc-base/store::engine_switch_tests::switch_second_commit_refused_e193' \
            crates/base/src/store/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=pending-unchecked \
            -- tests -p k2-mpc-base --lib store::engine_switch_tests
          timed plant_switch_table_not_additive plant switch-table-not-additive \
            'k2-mpc-base/store::engine_switch_tests::delete_while_pending' \
            crates/base/src/store/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=switch-table-not-additive \
            -- tests -p k2-mpc-base --lib store::engine_switch_tests
          timed plant_revert_split_commit plant revert-split-commit \
            'k2-mpc-base/store::engine_switch_tests::confirm_and_revert_interrupted' \
            crates/base/src/store/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=revert-split-commit \
            -- tests -p k2-mpc-base --lib store::engine_switch_tests
          timed plant_erasure_keeps_old_copy plant erasure-keeps-old-copy \
            'k2-mpc-base/store::engine_switch_tests::erasure_while_pending_confirms_first' \
            crates/base/src/store/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=erasure-keeps-old-copy \
            -- tests -p k2-mpc-base --lib store::engine_switch_tests
          # the native bit kept when a switch takes the store's last engine store
          # (MPC_FORMAT_PLANT, the kit's lib with the native engine) fails the bit row at its bit
          timed control_engine_switch_native control engine-switch-native -- tests -p k2-mpc-base --features native --lib store::engine_switch_tests
          timed plant_native_bit_kept plant native-bit-kept \
            'k2-mpc-base/store::engine_switch_tests::switch_to_standard_clears_the_bit_when_last' \
            crates/base/src/store/engine_switch_tests.rs 'row:' MPC_FORMAT_PLANT=native-bit-kept \
            -- tests -p k2-mpc-base --features native --lib store::engine_switch_tests
          # switching a doc's engine, the session's half (MPC_BETA_PLANT, the kit's lib with the
          # native engine): each plant alone fails the rows of session/live/engine_switch_tests.rs
          # named, each at a row assert (its message holds "row:")
          timed control_engine_switch_session control engine-switch-session -- tests -p k2-mpc-base --features native --lib session::live::engine_switch_tests
          # (a switch that reports success uncommitted fails every row that reads the switched doc
          # back; a changed row in the write fails every switch at its read-back, E192 commit)
          timed plant_session_switch_skips_commit plant switch-skips-commit \
            'k2-mpc-base/session::live::engine_switch_tests::a_fresh_stores_salt_is_written_by_the_switch_alone
             k2-mpc-base/session::live::engine_switch_tests::confirm_unopened_and_edited
             k2-mpc-base/session::live::engine_switch_tests::erasure_strong_form_reaches_every_copy
             k2-mpc-base/session::live::engine_switch_tests::refused_revert_writes_nothing
             k2-mpc-base/session::live::engine_switch_tests::refused_switch_writes_nothing
             k2-mpc-base/session::live::engine_switch_tests::restore_on_open_after_an_abrupt_stop
             k2-mpc-base/session::live::engine_switch_tests::restore_on_open_carries_an_older_kits_edit
             k2-mpc-base/session::live::engine_switch_tests::revert_before_confirm_restores_rows
             k2-mpc-base/session::live::engine_switch_tests::revert_carries_edits_since
             k2-mpc-base/session::live::engine_switch_tests::second_switch_and_demote_while_pending
             k2-mpc-base/session::live::engine_switch_tests::switch_closes_the_session
             k2-mpc-base/session::live::engine_switch_tests::switch_keeps_identity
             k2-mpc-base/session::live::engine_switch_tests::switch_keys_never_in_store
             k2-mpc-base/session::live::engine_switch_tests::switch_post_commit_mismatch_restores
             k2-mpc-base/session::live::engine_switch_tests::switch_round_trip_many_authors
             k2-mpc-base/session::live::engine_switch_tests::switch_round_trip_plain
             k2-mpc-base/session::live::engine_switch_tests::switch_round_trip_unicode
             k2-mpc-base/session::live::engine_switch_tests::switch_takes_outside_save_first
             k2-mpc-base/session::live::engine_switch_tests::switch_to_native_head_row
             k2-mpc-base/session::live::engine_switch_tests::switch_waits_then_closes' \
            crates/base/src/session/live/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=switch-skips-commit \
            -- tests -p k2-mpc-base --features native --lib session::live::engine_switch_tests
          timed plant_session_switch_verify_skipped plant switch-verify-skipped \
            'k2-mpc-base/session::live::engine_switch_tests::refused_switch_writes_nothing
             k2-mpc-base/session::live::engine_switch_tests::switch_verifies_before_commit' \
            crates/base/src/session/live/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=switch-verify-skipped \
            -- tests -p k2-mpc-base --features native --lib session::live::engine_switch_tests
          timed plant_session_switch_writes_rebuilt_rows plant switch-writes-rebuilt-rows \
            'k2-mpc-base/session::live::engine_switch_tests::a_fresh_stores_salt_is_written_by_the_switch_alone
             k2-mpc-base/session::live::engine_switch_tests::confirm_unopened_and_edited
             k2-mpc-base/session::live::engine_switch_tests::erasure_strong_form_reaches_every_copy
             k2-mpc-base/session::live::engine_switch_tests::refused_revert_writes_nothing
             k2-mpc-base/session::live::engine_switch_tests::refused_switch_writes_nothing
             k2-mpc-base/session::live::engine_switch_tests::restore_on_open_carries_an_older_kits_edit
             k2-mpc-base/session::live::engine_switch_tests::revert_before_confirm_restores_rows
             k2-mpc-base/session::live::engine_switch_tests::revert_carries_edits_since
             k2-mpc-base/session::live::engine_switch_tests::second_switch_and_demote_while_pending
             k2-mpc-base/session::live::engine_switch_tests::switch_base_after_switch
             k2-mpc-base/session::live::engine_switch_tests::switch_closes_the_session
             k2-mpc-base/session::live::engine_switch_tests::switch_keeps_identity
             k2-mpc-base/session::live::engine_switch_tests::switch_keys_never_in_store
             k2-mpc-base/session::live::engine_switch_tests::switch_post_commit_mismatch_restores
             k2-mpc-base/session::live::engine_switch_tests::switch_round_trip_many_authors
             k2-mpc-base/session::live::engine_switch_tests::switch_round_trip_plain
             k2-mpc-base/session::live::engine_switch_tests::switch_round_trip_unicode
             k2-mpc-base/session::live::engine_switch_tests::switch_takes_outside_save_first
             k2-mpc-base/session::live::engine_switch_tests::switch_to_native_head_row
             k2-mpc-base/session::live::engine_switch_tests::switch_waits_then_closes' \
            crates/base/src/session/live/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=switch-writes-rebuilt-rows \
            -- tests -p k2-mpc-base --features native --lib session::live::engine_switch_tests
          timed plant_session_switch_open_check_skipped plant switch-open-check-skipped \
            'k2-mpc-base/session::live::engine_switch_tests::switch_refused_while_busy' \
            crates/base/src/session/live/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=switch-open-check-skipped \
            -- tests -p k2-mpc-base --features native --lib session::live::engine_switch_tests
          timed plant_session_switch_keeps_session plant switch-keeps-session \
            'k2-mpc-base/session::live::engine_switch_tests::switch_closes_the_session
             k2-mpc-base/session::live::engine_switch_tests::switch_waits_then_closes' \
            crates/base/src/session/live/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=switch-keeps-session \
            -- tests -p k2-mpc-base --features native --lib session::live::engine_switch_tests
          timed plant_session_switch_unlocked_build plant switch-unlocked-build \
            'k2-mpc-base/session::live::engine_switch_tests::switch_waits_then_closes' \
            crates/base/src/session/live/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=switch-unlocked-build \
            -- tests -p k2-mpc-base --features native --lib session::live::engine_switch_tests
          timed plant_session_switch_gate_ignored plant switch-gate-ignored \
            'k2-mpc-base/session::live::engine_switch_tests::refused_to_native_on_a_fresh_store_writes_nothing
             k2-mpc-base/session::live::engine_switch_tests::switch_to_native_gate_and_limits' \
            crates/base/src/session/live/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=switch-gate-ignored \
            -- tests -p k2-mpc-base --features native --lib session::live::engine_switch_tests
          timed plant_session_revert_drops_edits plant revert-drops-edits \
            'k2-mpc-base/session::live::engine_switch_tests::refused_revert_writes_nothing
             k2-mpc-base/session::live::engine_switch_tests::revert_carries_edits_since' \
            crates/base/src/session/live/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=revert-drops-edits \
            -- tests -p k2-mpc-base --features native --lib session::live::engine_switch_tests
          timed plant_session_revert_carry_drops_run plant revert-carry-drops-run \
            'k2-mpc-base/session::live::engine_switch_tests::restore_on_open_carries_an_older_kits_edit
             k2-mpc-base/session::live::engine_switch_tests::revert_carries_edits_since' \
            crates/base/src/session/live/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=revert-carry-drops-run \
            -- tests -p k2-mpc-base --features native --lib session::live::engine_switch_tests
          timed plant_session_erasure_keeps_old_copy plant erasure-keeps-old-copy \
            'k2-mpc-base/session::live::engine_switch_tests::erasure_strong_form_reaches_every_copy' \
            crates/base/src/session/live/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=erasure-keeps-old-copy \
            -- tests -p k2-mpc-base --features native --lib session::live::engine_switch_tests
          timed plant_session_switch_unverified_served plant switch-unverified-served \
            'k2-mpc-base/session::live::engine_switch_tests::restore_on_open_after_an_abrupt_stop
             k2-mpc-base/session::live::engine_switch_tests::restore_on_open_carries_an_older_kits_edit' \
            crates/base/src/session/live/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=switch-unverified-served \
            -- tests -p k2-mpc-base --features native --lib session::live::engine_switch_tests
          # (a restore on open that puts the old copy back without the edits made since fails
          # the older kit's edit at its restoring open)
          timed plant_session_switch_unverified_restore_drops_edits plant switch-unverified-restore-drops-edits \
            'k2-mpc-base/session::live::engine_switch_tests::restore_on_open_carries_an_older_kits_edit' \
            crates/base/src/session/live/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=switch-unverified-restore-drops-edits \
            -- tests -p k2-mpc-base --features native --lib session::live::engine_switch_tests
          # (refused means nothing written: the cap checked after the keys, which make a fresh store's
          # salt, fails the fresh-store row at its cap; the busy checks after them, at alone_only;
          # the write-back before the check before the commit, the refused-switch row at that check;
          # a revert's keys after its flush, and its write-back before its carry's check, the
          # refused-revert row at each)
          timed plant_session_switch_cap_after_keys plant switch-cap-after-keys \
            'k2-mpc-base/session::live::engine_switch_tests::refused_to_native_on_a_fresh_store_writes_nothing' \
            crates/base/src/session/live/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=switch-cap-after-keys \
            -- tests -p k2-mpc-base --features native --lib session::live::engine_switch_tests
          # the busy checks after the keys
          timed plant_session_switch_busy_after_keys plant switch-busy-after-keys \
            'k2-mpc-base/session::live::engine_switch_tests::refused_to_native_on_a_fresh_store_writes_nothing' \
            crates/base/src/session/live/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=switch-busy-after-keys \
            -- tests -p k2-mpc-base --features native --lib session::live::engine_switch_tests
          # the write-back before the check before the commit
          timed plant_session_switch_check_after_write_back plant switch-check-after-write-back \
            'k2-mpc-base/session::live::engine_switch_tests::refused_switch_writes_nothing' \
            crates/base/src/session/live/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=switch-check-after-write-back \
            -- tests -p k2-mpc-base --features native --lib session::live::engine_switch_tests
          # a revert's keys after its flush
          timed plant_session_revert_keys_after_flush plant revert-keys-after-flush \
            'k2-mpc-base/session::live::engine_switch_tests::refused_revert_writes_nothing' \
            crates/base/src/session/live/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=revert-keys-after-flush \
            -- tests -p k2-mpc-base --features native --lib session::live::engine_switch_tests
          # a revert's write-back before its carry's check
          timed plant_session_revert_check_after_write_back plant revert-check-after-write-back \
            'k2-mpc-base/session::live::engine_switch_tests::refused_revert_writes_nothing' \
            crates/base/src/session/live/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=revert-check-after-write-back \
            -- tests -p k2-mpc-base --features native --lib session::live::engine_switch_tests
          # a fresh store's salt written when the keys are asked, not in the switch's commit: the
          # fresh-store salt row fails at its first case's file, the refused-switch row at its
          # check before the commit to the native engine
          timed plant_session_switch_salt_before_commit plant switch-salt-before-commit \
            'k2-mpc-base/session::live::engine_switch_tests::a_fresh_stores_salt_is_written_by_the_switch_alone
             k2-mpc-base/session::live::engine_switch_tests::refused_switch_writes_nothing' \
            crates/base/src/session/live/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=switch-salt-before-commit \
            -- tests -p k2-mpc-base --features native --lib session::live::engine_switch_tests
          # grouped commits (MPC_BETA_PLANT, the kit's lib): each plant alone fails its row of
          # session/grouped_commit_tests.rs at that row's own assertion
          timed control_grouped control grouped -- tests -p k2-mpc-base --lib session::grouped_commit_tests
          timed plant_g_durable_claimed_early plant durable-claimed-early \
            'k2-mpc-base/session::grouped_commit_tests::grouped_commits_survive_a_kill_as_a_prefix' \
            crates/base/src/session/grouped_commit_tests.rs 'every change known durable is kept' MPC_BETA_PLANT=durable-claimed-early \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::grouped_commits_survive_a_kill_as_a_prefix
          timed plant_g_write_back_skips_barrier plant write-back-skips-barrier \
            'k2-mpc-base/session::grouped_commit_tests::a_write_back_is_never_ahead_of_the_store' \
            crates/base/src/session/grouped_commit_tests.rs 'ahead of the store' MPC_BETA_PLANT=write-back-skips-barrier \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::a_write_back_is_never_ahead_of_the_store
          timed plant_g_group_changes_ignored plant group-changes-ignored \
            'k2-mpc-base/session::grouped_commit_tests::the_group_bound_holds' \
            crates/base/src/session/grouped_commit_tests.rs 'the count bound' MPC_BETA_PLANT=group-changes-ignored \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::the_group_bound_holds
          timed plant_g_group_ms_ignored plant group-ms-ignored \
            'k2-mpc-base/session::grouped_commit_tests::the_group_bound_holds' \
            crates/base/src/session/grouped_commit_tests.rs 'the time bound at the tick' MPC_BETA_PLANT=group-ms-ignored \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::the_group_bound_holds
          timed plant_g_rollback_keeps_live_docs plant rollback-keeps-live-docs \
            'k2-mpc-base/session::grouped_commit_tests::a_failed_durable_commit_reloads_every_live_doc' \
            crates/base/src/session/grouped_commit_tests.rs 'left RolledBack' MPC_BETA_PLANT=rollback-keeps-live-docs \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::a_failed_durable_commit_reloads_every_live_doc
          timed plant_g_rollback_skips_yrs plant rollback-skips-yrs \
            'k2-mpc-base/session::grouped_commit_tests::a_failed_durable_commit_reloads_every_live_doc' \
            crates/base/src/session/grouped_commit_tests.rs 'left RolledBack' MPC_BETA_PLANT=rollback-skips-yrs \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::a_failed_durable_commit_reloads_every_live_doc
          # the tier-0 sessions closed before the reopen: closing them after the reloads (as
          # before) fails the tier-0 window row at the window read's refusal (the read served the
          # version the store lost)
          timed plant_g_rollback_closes_blobs_late plant rollback-closes-blobs-late \
            'k2-mpc-base/session::grouped_commit_tests::a_tier0_write_between_the_reopen_and_the_reload_is_refused' \
            crates/base/src/session/grouped_commit_tests.rs 'the tier-0 read in the window is refused' MPC_BETA_PLANT=rollback-closes-blobs-late \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::a_tier0_write_between_the_reopen_and_the_reload_is_refused
          # the rollback epoch: a change between the store's reopen and the doc's reload is
          # refused until the reload; checking the reopen alone fails the Yrs row (and, with the
          # native engine, the native row) at the window's refusal
          timed plant_g_rollback_epoch_skipped plant rollback-epoch-skipped \
            'k2-mpc-base/session::grouped_commit_tests::a_change_between_the_reopen_and_the_reload_is_refused_yrs' \
            crates/base/src/session/grouped_commit_tests.rs 'the edit in the window is refused' MPC_BETA_PLANT=rollback-epoch-skipped \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::a_change_between_the_reopen_and_the_reload_is_refused_yrs
          timed control_grouped_native control grouped-native -- tests -p k2-mpc-base --features native --lib session::grouped_commit_tests::a_change_between_the_reopen_and_the_reload
          timed plant_g_rollback_epoch_skipped_native plant rollback-epoch-skipped \
            'k2-mpc-base/session::grouped_commit_tests::a_change_between_the_reopen_and_the_reload_is_refused_yrs
             k2-mpc-base/session::grouped_commit_tests::a_change_between_the_reopen_and_the_reload_is_refused_native' \
            crates/base/src/session/grouped_commit_tests.rs 'the edit in the window is refused' MPC_BETA_PLANT=rollback-epoch-skipped \
            -- tests -p k2-mpc-base --features native --lib session::grouped_commit_tests::a_change_between_the_reopen_and_the_reload
          timed plant_g_no_rotation_after_recovery plant no-rotation-after-recovery \
            'k2-mpc-base/session::grouped_commit_tests::a_lost_version_is_refused_and_no_id_is_reissued' \
            crates/base/src/session/grouped_commit_tests.rs 'writer after the loss is fresh' MPC_BETA_PLANT=no-rotation-after-recovery \
            -- tests -p k2-mpc-base --features native --lib session::grouped_commit_tests::a_lost_version_is_refused_and_no_id_is_reissued
          # in the process, the connections left open on the text that held the lost changes
          timed plant_g_rollback_keeps_connections plant rollback-keeps-connections \
            'k2-mpc-base/session::grouped_commit_tests::a_lost_version_is_refused_and_no_id_is_reissued' \
            crates/base/src/session/grouped_commit_tests.rs 'made the lost changes was closed' MPC_BETA_PLANT=rollback-keeps-connections \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::a_lost_version_is_refused_and_no_id_is_reissued
          timed plant_g_seq_floor_ignored plant seq-floor-ignored \
            'k2-mpc-base/session::grouped_commit_tests::a_lost_version_is_refused_and_no_id_is_reissued' \
            crates/base/src/session/grouped_commit_tests.rs 'is refused base_expired' MPC_BETA_PLANT=seq-floor-ignored \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::a_lost_version_is_refused_and_no_id_is_reissued
          timed plant_g_blob_floor_ignored plant blob-floor-ignored \
            'k2-mpc-base/session::grouped_commit_tests::a_lost_blob_version_is_refused_and_no_blob_version_is_reissued' \
            crates/base/src/session/grouped_commit_tests.rs 'is refused base_expired' MPC_BETA_PLANT=blob-floor-ignored \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::a_lost_blob_version_is_refused_and_no_blob_version_is_reissued
          timed plant_g_barrier_skipped_flush plant barrier-skipped-flush \
            'k2-mpc-base/session::grouped_commit_tests::barriers_make_the_group_durable' \
            crates/base/src/session/grouped_commit_tests.rs 'the barrier flush makes every commit before it durable' MPC_BETA_PLANT=barrier-skipped-flush \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::barriers_make_the_group_durable
          timed plant_g_barrier_skipped_close plant barrier-skipped-close \
            'k2-mpc-base/session::grouped_commit_tests::barriers_make_the_group_durable' \
            crates/base/src/session/grouped_commit_tests.rs 'the barrier close makes every commit before it durable' MPC_BETA_PLANT=barrier-skipped-close \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::barriers_make_the_group_durable
          timed plant_g_barrier_skipped_unload plant barrier-skipped-unload \
            'k2-mpc-base/session::grouped_commit_tests::barriers_make_the_group_durable' \
            crates/base/src/session/grouped_commit_tests.rs 'the barrier unload makes every commit before it durable' MPC_BETA_PLANT=barrier-skipped-unload \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::barriers_make_the_group_durable
          timed plant_g_barrier_skipped_release plant barrier-skipped-release \
            'k2-mpc-base/session::grouped_commit_tests::barriers_make_the_group_durable' \
            crates/base/src/session/grouped_commit_tests.rs 'the barrier release makes every commit before it durable' MPC_BETA_PLANT=barrier-skipped-release \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::barriers_make_the_group_durable
          timed plant_g_barrier_skipped_delete plant barrier-skipped-delete \
            'k2-mpc-base/session::grouped_commit_tests::barriers_make_the_group_durable' \
            crates/base/src/session/grouped_commit_tests.rs 'the barrier delete makes every commit before it durable' MPC_BETA_PLANT=barrier-skipped-delete \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::barriers_make_the_group_durable
          timed plant_g_barrier_skipped_rewrite plant barrier-skipped-rewrite \
            'k2-mpc-base/session::grouped_commit_tests::barriers_make_the_group_durable' \
            crates/base/src/session/grouped_commit_tests.rs 'the barrier rewrite makes every commit before it durable' MPC_BETA_PLANT=barrier-skipped-rewrite \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::barriers_make_the_group_durable
          timed plant_g_barrier_skipped_purge plant barrier-skipped-purge \
            'k2-mpc-base/session::grouped_commit_tests::barriers_make_the_group_durable' \
            crates/base/src/session/grouped_commit_tests.rs 'the barrier purge makes every commit before it durable' MPC_BETA_PLANT=barrier-skipped-purge \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::barriers_make_the_group_durable
          timed plant_g_barrier_skipped_demote plant barrier-skipped-demote \
            'k2-mpc-base/session::grouped_commit_tests::barriers_make_the_group_durable' \
            crates/base/src/session/grouped_commit_tests.rs 'the barrier demote makes every commit before it durable' MPC_BETA_PLANT=barrier-skipped-demote \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::barriers_make_the_group_durable
          timed plant_g_barrier_skipped_promote plant barrier-skipped-promote \
            'k2-mpc-base/session::grouped_commit_tests::barriers_make_the_group_durable' \
            crates/base/src/session/grouped_commit_tests.rs 'the barrier promote makes every commit before it durable' MPC_BETA_PLANT=barrier-skipped-promote \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::barriers_make_the_group_durable
          # the live switch of the durability (SessionManager::set_commit_durability): its commit
          # made an ordinary one (the group left waiting) fails the switch-to-Immediate row at its
          # durable-at-once assert; the setting changed at once, with no flush and no writer held,
          # fails the race row at its switch assert
          timed plant_g_durability_switch_skips_flush plant durability-switch-skips-flush \
            'k2-mpc-base/session::grouped_commit_tests::a_switch_to_immediate_makes_the_group_durable_at_once' \
            crates/base/src/session/grouped_commit_tests.rs 'makes every change before it durable at once' MPC_BETA_PLANT=durability-switch-skips-flush \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::a_switch_to_immediate_makes_the_group_durable_at_once
          timed plant_g_durability_switch_mid_group plant durability-switch-mid-group \
            'k2-mpc-base/session::grouped_commit_tests::a_switch_racing_edits_loses_and_tears_nothing' \
            crates/base/src/session/grouped_commit_tests.rs 'every switch leaves every commit before it durable' MPC_BETA_PLANT=durability-switch-mid-group \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::a_switch_racing_edits_loses_and_tears_nothing
          # the switch in its caller's lane again (an agent's): it waits behind every person's
          # edit queued ahead at each release, so it goes in past K commits, caught at the row's
          # assert
          timed plant_g_durability_switch_agent_lane plant durability-switch-agent-lane \
            'k2-mpc-base/session::grouped_commit_tests::a_durability_switch_waits_a_bounded_number_of_commits' \
            crates/base/src/session/grouped_commit_tests.rs 'a durability switch waited' MPC_BETA_PLANT=durability-switch-agent-lane \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::a_durability_switch_waits_a_bounded_number_of_commits
          # files under a doc root are opened without following links (session/beneath.rs): the
          # module opening with link-following (the folders by a plain openat, the file without
          # O_NOFOLLOW) reads a folder swapped for a link to a folder outside the root, caught at
          # the deterministic row's outside-byte assert
          timed control_open_beneath control open-beneath -- tests -p k2-mpc-base --lib session::open_beneath_tests session::beneath::tests
          timed plant_beneath_follows_links plant beneath-follows-links \
            'k2-mpc-base/session::open_beneath_tests::a_folder_swapped_for_a_link_before_the_first_read_is_refused' \
            crates/base/src/session/open_beneath_tests.rs 'an outside byte was read' MPC_BETA_PLANT=beneath-follows-links \
            -- tests -p k2-mpc-base --lib session::open_beneath_tests::a_folder_swapped_for_a_link_before_the_first_read_is_refused
          # only the path from the root to the file is checked: the module refusing a folder that
          # holds any link (the whole folder checked) refuses the documents of a root holding a
          # host's own links, caught at the guard row's first open
          timed plant_beneath_refuses_folder_links plant beneath-refuses-folder-links \
            'k2-mpc-base/session::open_beneath_tests::unrelated_links_in_the_root_refuse_no_document' \
            crates/base/src/session/open_beneath_tests.rs 'refused by a link elsewhere in the root' MPC_BETA_PLANT=beneath-refuses-folder-links \
            -- tests -p k2-mpc-base --lib session::open_beneath_tests::unrelated_links_in_the_root_refuse_no_document
          # a write-back never makes the file and never writes over another program's file put
          # in its place (session/beneath.rs, v0.28.4): the write letting a missing file be made
          # again brings back a file deleted in the save's gap, caught at the delete rows'
          # assert; the check of the file swapped out skipped writes over an app's rename-save,
          # caught at the app rows' assert
          timed control_writeback_missing control writeback-missing -- tests -p k2-mpc-base --lib session::writeback_missing_tests session::beneath::tests
          timed plant_writeback_creates_missing plant writeback-creates-missing \
            'k2-mpc-base/session::writeback_missing_tests::a_delete_in_the_save_gap_stays_deleted
             k2-mpc-base/session::writeback_missing_tests::a_blob_delete_in_the_save_gap_stays_deleted
             k2-mpc-base/session::writeback_missing_tests::a_given_up_save_reports_as_a_delete_before_it
             k2-mpc-base/session::beneath::tests::a_write_back_replaces_only_the_file_it_looked_at | crates/base/src/session/beneath/tests.rs | a deleted file came back' \
            crates/base/src/session/writeback_missing_tests.rs 'a deleted file came back' MPC_BETA_PLANT=writeback-creates-missing \
            -- tests -p k2-mpc-base --lib session::writeback_missing_tests session::beneath::tests
          timed plant_writeback_skips_identity plant writeback-skips-identity \
            'k2-mpc-base/session::writeback_missing_tests::an_app_rename_in_the_save_gap_is_kept
             k2-mpc-base/session::writeback_missing_tests::a_blob_app_rename_in_the_save_gap_is_kept
             k2-mpc-base/session::beneath::tests::a_write_back_replaces_only_the_file_it_looked_at | crates/base/src/session/beneath/tests.rs | the app'"'"'s file was lost' \
            crates/base/src/session/writeback_missing_tests.rs 'the app'"'"'s file was lost' MPC_BETA_PLANT=writeback-skips-identity \
            -- tests -p k2-mpc-base --lib session::writeback_missing_tests session::beneath::tests
          # grouped commits with the native engine: a native cut's barrier skipped
          timed control_grouped_native control grouped-native -- tests -p k2-mpc-base --features native --lib session::grouped_commit_tests
          timed plant_g_barrier_skipped_cut plant barrier-skipped-cut \
            'k2-mpc-base/session::grouped_commit_tests::barriers_make_the_group_durable' \
            crates/base/src/session/grouped_commit_tests.rs 'the barrier cut makes every commit before it durable' MPC_BETA_PLANT=barrier-skipped-cut \
            -- tests -p k2-mpc-base --features native --lib session::grouped_commit_tests::barriers_make_the_group_durable
          # the native Beta's plants that run without the engine (MPC_BETA_PLANT, the kit's lib):
          # the cut cadence's settings and rules (session/native_beta_tests.rs), the cut queue
          # (session/cut_queue_tests.rs), a native refusal's exit (errors/tests.rs) and the memory
          # release (memory.rs); each alone fails the rows its docs name, at their own assertions
          timed control_beta_cadence control beta-cadence -- tests -p k2-mpc-base --lib session::native_beta_tests
          timed plant_bytes_before_t plant bytes-before-t \
            'k2-mpc-base/session::native_beta_tests::the_cadence_above_30k_waits_for_the_bytes' \
            crates/base/src/session/native_beta_tests.rs 'never due before T(n)' MPC_BETA_PLANT=bytes-before-t \
            -- tests -p k2-mpc-base --lib session::native_beta_tests
          timed plant_bytes_rule_below_30k plant bytes-rule-below-30k \
            'k2-mpc-base/session::native_beta_tests::the_cadence_below_30k_is_the_t_rule' \
            crates/base/src/session/native_beta_tests.rs 'whatever the tail'\''s bytes' MPC_BETA_PLANT=bytes-rule-below-30k \
            -- tests -p k2-mpc-base --lib session::native_beta_tests
          timed plant_bytes_rule_ignored plant bytes-rule-ignored \
            'k2-mpc-base/session::native_beta_tests::forced_stays_live_above_30k
             k2-mpc-base/session::native_beta_tests::the_cadence_above_30k_waits_for_the_bytes' \
            crates/base/src/session/native_beta_tests.rs 'row: n=' MPC_BETA_PLANT=bytes-rule-ignored \
            -- tests -p k2-mpc-base --lib session::native_beta_tests
          timed plant_cadence_unchecked plant cadence-unchecked \
            'k2-mpc-base/session::native_beta_tests::the_cadence_byte_settings_are_checked_and_listed
             k2-mpc-base/session::native_beta_tests::the_cut_cadence_is_checked_and_defaults_to_the_betas' \
            crates/base/src/session/native_beta_tests.rs 'is refused' MPC_BETA_PLANT=cadence-unchecked \
            -- tests -p k2-mpc-base --lib session::native_beta_tests
          timed plant_forced_dead_above_30k plant forced-dead-above-30k \
            'k2-mpc-base/session::native_beta_tests::forced_stays_live_above_30k' \
            crates/base/src/session/native_beta_tests.rs 'forced' MPC_BETA_PLANT=forced-dead-above-30k \
            -- tests -p k2-mpc-base --lib session::native_beta_tests
          # a person's save a stored file (a blob doc) couldn't record
          # (session/native_beta_tests/unrecorded_saves.rs): the file taken as seen all the same, as
          # it was, so the next write goes over the save; a conflict copy left beside the file by
          # each failed try
          timed control_unrecorded_saves control unrecorded-saves -- tests -p k2-mpc-base --lib session::native_beta_tests::unrecorded_saves
          timed plant_unrecorded_save_counts_as_seen plant unrecorded-save-counts-as-seen \
            'k2-mpc-base/session::native_beta_tests::unrecorded_saves::no_write_goes_over_a_save_a_stored_file_couldnt_record
             k2-mpc-base/session::native_beta_tests::unrecorded_saves::nothing_the_kit_does_goes_over_a_save_a_stored_file_couldnt_record
             k2-mpc-base/session::native_beta_tests::unrecorded_saves::ten_failed_tries_leave_nothing_behind
             k2-mpc-base/session::native_beta_tests::unrecorded_saves::the_tick_tries_a_save_it_cant_record_ever_less_often
             k2-mpc-base/session::native_beta_tests::unrecorded_saves::a_save_made_while_the_doc_was_closed_is_kept_too
             k2-mpc-base/session::native_beta_tests::unrecorded_saves::a_full_disk_then_space_again_keeps_the_save | crates/base/src/session/native_beta_tests/unrecorded_saves.rs | the save is in a version
             k2-mpc-base/session::native_beta_tests::unrecorded_saves::a_refused_write_says_why_and_what_to_do | crates/base/src/session/native_beta_tests/unrecorded_saves.rs | row: refused' \
            crates/base/src/session/native_beta_tests/unrecorded_saves.rs 'the save is in the file' MPC_BETA_PLANT=unrecorded-save-counts-as-seen \
            -- tests -p k2-mpc-base --lib session::native_beta_tests::unrecorded_saves
          timed plant_conflict_copy_left_behind plant conflict-copy-left-behind \
            'k2-mpc-base/session::native_beta_tests::unrecorded_saves::ten_failed_tries_leave_nothing_behind
             k2-mpc-base/session::native_beta_tests::unrecorded_saves::nothing_the_kit_does_goes_over_a_save_a_stored_file_couldnt_record | crates/base/src/session/native_beta_tests/unrecorded_saves.rs | one copy of the agent' \
            crates/base/src/session/native_beta_tests/unrecorded_saves.rs 'no copy left by try' MPC_BETA_PLANT=conflict-copy-left-behind \
            -- tests -p k2-mpc-base --lib session::native_beta_tests::unrecorded_saves
          # a live doc's purge taking whatever its file holds for the synced bytes, as it did: a save
          # whose merge failed, and a file the doc declined, are written over, on both engines
          timed plant_purge_names_any_bytes plant purge-names-any-bytes \
            'k2-mpc-base/session::native_beta_tests::unrecorded_saves::a_purge_never_takes_an_unmerged_save_for_the_synced_bytes
             k2-mpc-base/session::native_beta_tests::unrecorded_saves::a_purge_never_takes_a_declined_file_for_the_synced_bytes | crates/base/src/session/native_beta_tests/unrecorded_saves.rs | never written over' \
            crates/base/src/session/native_beta_tests/unrecorded_saves.rs 'the save survives the purge' MPC_BETA_PLANT=purge-names-any-bytes \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::unrecorded_saves
          # a merge over the size limit failing the look, as it did, instead of keeping both
          timed plant_merge_over_the_limit_fails plant merge-over-the-limit-fails \
            'k2-mpc-base/session::native_beta_tests::unrecorded_saves::a_merge_over_the_limit_keeps_both' \
            crates/base/src/session/native_beta_tests/unrecorded_saves.rs 'taken in, both kept' MPC_BETA_PLANT=merge-over-the-limit-fails \
            -- tests -p k2-mpc-base --lib session::native_beta_tests::unrecorded_saves
          # a connection's own id (session/native_beta_tests/connection_ids.rs), on both engines: the
          # writer's told instead, as it was; which connection made a change not stored; its marks
          # never dropped; a compacted change's writer guessed from its author, as it was, or not
          # kept at the compaction; a standard doc's writers retired by a stop, as they were
          timed control_connection_ids control connection-ids -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::connection_ids
          timed plant_wire_id_is_the_writers plant wire-id-is-the-writers \
            'k2-mpc-base/session::native_beta_tests::connection_ids::a_sleeping_tab_never_takes_the_next_holders_changes_for_its_own | crates/base/src/session/native_beta_tests/connection_ids.rs | change is not its own
             k2-mpc-base/session::native_beta_tests::connection_ids::the_command_lines_changes_are_not_a_sleeping_tabs | crates/base/src/session/native_beta_tests/connection_ids.rs | not the command line
             k2-mpc-base/session::native_beta_tests::connection_ids::carets_and_the_roster_name_the_connection | crates/base/src/session/native_beta_tests/connection_ids.rs | its own id
             k2-mpc-base/session::native_beta_tests::connection_ids::after_a_kill_a_tab_finds_its_own_edit_and_nothing_else
             k2-mpc-base/session::native_beta_tests::connection_ids::a_reclaim_that_keeps_its_writer_keeps_its_id
             k2-mpc-base/session::native_beta_tests::connection_ids::a_writer_and_a_connections_id_are_never_the_same_number
             k2-mpc-base/session::native_beta_tests::connection_ids::after_a_purge_or_a_rewrite_no_change_is_another_tabs
             k2-mpc-base/session::native_beta_tests::connection_ids::from_before_the_window_a_tab_gets_the_whole_text
             k2-mpc-base/session::native_beta_tests::connection_ids::a_compacted_change_is_never_another_tabs
             k2-mpc-base/session::native_beta_tests::connection_ids::the_marks_level_off_over_a_year
             k2-mpc-base/session::native_beta_tests::connection_ids::a_deleted_docs_marks_go' \
            crates/base/src/session/native_beta_tests/connection_ids.rs 'row: ' MPC_BETA_PLANT=wire-id-is-the-writers \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::connection_ids
          timed plant_life_marks_not_stored plant life-marks-not-stored \
            'k2-mpc-base/session::native_beta_tests::connection_ids::a_sleeping_tab_never_takes_the_next_holders_changes_for_its_own | crates/base/src/session/native_beta_tests/connection_ids.rs | after a restart, its own
             k2-mpc-base/session::native_beta_tests::connection_ids::after_a_kill_a_tab_finds_its_own_edit_and_nothing_else | crates/base/src/session/native_beta_tests/connection_ids.rs | its own edit alone
             k2-mpc-base/session::native_beta_tests::connection_ids::a_reclaim_that_keeps_its_writer_keeps_its_id
             k2-mpc-base/session::native_beta_tests::connection_ids::a_writer_and_a_connections_id_are_never_the_same_number
             k2-mpc-base/session::native_beta_tests::connection_ids::after_a_purge_or_a_rewrite_no_change_is_another_tabs
             k2-mpc-base/session::native_beta_tests::connection_ids::a_compacted_change_is_never_another_tabs
             k2-mpc-base/session::native_beta_tests::connection_ids::the_marks_level_off_over_a_year
             k2-mpc-base/session::native_beta_tests::connection_ids::a_deleted_docs_marks_go' \
            crates/base/src/session/native_beta_tests/connection_ids.rs 'row: ' MPC_BETA_PLANT=life-marks-not-stored \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::connection_ids
          timed plant_life_marks_never_dropped plant life-marks-never-dropped \
            'k2-mpc-base/session::native_beta_tests::connection_ids::the_marks_level_off_over_a_year' \
            crates/base/src/session/native_beta_tests/connection_ids.rs 'the marks after a year' MPC_BETA_PLANT=life-marks-never-dropped \
            -- tests -p k2-mpc-base --lib session::native_beta_tests::connection_ids
          timed plant_compacted_writer_guessed plant compacted-writer-guessed \
            'k2-mpc-base/session::native_beta_tests::connection_ids::a_compacted_change_is_never_another_tabs | crates/base/src/session/native_beta_tests/connection_ids.rs | only its own
             k2-mpc-base/session::native_beta_tests::connection_ids::after_a_purge_or_a_rewrite_no_change_is_another_tabs' \
            crates/base/src/session/native_beta_tests/connection_ids.rs 'row: ' MPC_BETA_PLANT=compacted-writer-guessed \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::connection_ids
          timed plant_compacted_writers_not_kept plant compacted-writers-not-kept \
            'k2-mpc-base/session::native_beta_tests::connection_ids::a_compacted_change_is_never_another_tabs | crates/base/src/session/native_beta_tests/connection_ids.rs | what it deleted too
             k2-mpc-base/session::native_beta_tests::connection_ids::what_a_compaction_keeps_levels_off' \
            crates/base/src/session/native_beta_tests/connection_ids.rs 'one for each change of writer' MPC_BETA_PLANT=compacted-writers-not-kept \
            -- tests -p k2-mpc-base --lib session::native_beta_tests::connection_ids
          timed plant_standard_writers_retired plant standard-writers-retired \
            'k2-mpc-base/session::native_beta_tests::connection_ids::after_a_kill_a_tab_finds_its_own_edit_and_nothing_else | crates/base/src/session/native_beta_tests/connection_ids.rs | the writer
             k2-mpc-base/session::grouped_commit_tests::a_tab_that_saw_a_lost_change_takes_nothing_for_its_own | crates/base/src/session/grouped_commit_tests.rs | no new writer
             k2-mpc-base/session::grouped_commit_tests::a_lost_version_is_refused_and_no_id_is_reissued' \
            crates/base/src/session/grouped_commit_tests.rs 'keeps its writer' MPC_BETA_PLANT=standard-writers-retired \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::connection_ids session::grouped_commit_tests
          # a reader with a device key counted as a writer of the doc, as it was
          timed control_writers_cap control writers-cap -- tests -p k2-mpc-base --test writers_cap
          timed plant_reader_counts_writer plant reader-counts-writer \
            'k2-mpc-base::writers_cap/cap_a_reader_takes_no_room' \
            crates/base/tests/writers_cap.rs 'row: Tab: p2 may write, and can' MPC_STRUCT_MUTANT=reader-counts-writer \
            -- tests -p k2-mpc-base --test writers_cap
          # one document's damaged rows, or a later kit's keys, keeping the whole store shut
          timed plant_damaged_doc_shuts_the_store plant damaged-doc-shuts-the-store \
            'k2-mpc-base/store::tests::a_damaged_doc_never_shuts_the_store_after_a_stop | crates/base/src/store/tests.rs | the store opens
             k2-mpc-base/session::grouped_commit_tests::damaged_rows::one_docs_damaged_rows_keep_no_other_doc_shut' \
            crates/base/src/session/grouped_commit_tests/damaged_rows.rs 'docs (its own), Garbage, stored false, after a stop: the store opens' MPC_BETA_PLANT=damaged-doc-shuts-the-store \
            -- tests -p k2-mpc-base --lib store::tests::a_damaged_doc_never_shuts_the_store_after_a_stop session::grouped_commit_tests::damaged_rows
          timed plant_damaged_snapshot_shuts_the_store plant damaged-snapshot-shuts-the-store \
            'k2-mpc-base/session::grouped_commit_tests::damaged_rows::one_docs_damaged_rows_keep_no_other_doc_shut
             k2-mpc-base/session::grouped_commit_tests::damaged_rows::a_number_no_doc_can_have_never_starts_its_versions_again | crates/base/src/session/grouped_commit_tests/damaged_rows.rs | , after a stop: the store opens
             k2-mpc-base/session::grouped_commit_tests::damaged_rows::a_version_with_its_change_kept_is_never_called_lost | crates/base/src/session/grouped_commit_tests/damaged_rows.rs | row: the store opens' \
            crates/base/src/session/grouped_commit_tests/damaged_rows.rs 'snapshots (its own), Garbage, stored false, after a stop: the store opens' MPC_BETA_PLANT=damaged-snapshot-shuts-the-store \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::damaged_rows
          timed plant_damaged_version_shuts_the_store plant damaged-version-shuts-the-store \
            'k2-mpc-base/session::grouped_commit_tests::damaged_rows::one_docs_damaged_rows_keep_no_other_doc_shut' \
            crates/base/src/session/grouped_commit_tests/damaged_rows.rs 'blob_versions (its own), Garbage, stored true, after a close: the store opens' MPC_BETA_PLANT=damaged-version-shuts-the-store \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::damaged_rows
          timed plant_damaged_removal_shuts_the_store plant damaged-removal-shuts-the-store \
            'k2-mpc-base/session::grouped_commit_tests::damaged_rows::one_docs_damaged_rows_keep_no_other_doc_shut' \
            crates/base/src/session/grouped_commit_tests/damaged_rows.rs 'doc_removals (put there), Garbage, stored false, after a close: the store opens' MPC_BETA_PLANT=damaged-removal-shuts-the-store \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::damaged_rows
          # a doc the recovery couldn't read: given versions again, or its kept ones called lost
          timed plant_skipped_doc_loads plant skipped-doc-loads \
            'k2-mpc-base/session::grouped_commit_tests::damaged_rows::a_number_no_doc_can_have_never_starts_its_versions_again
             k2-mpc-base/store::tests::a_doc_a_recovery_skipped_is_given_no_version_again | crates/base/src/store/tests.rs | row: no version' \
            crates/base/src/session/grouped_commit_tests/damaged_rows.rs 'given out twice' MPC_BETA_PLANT=skipped-doc-loads \
            -- tests -p k2-mpc-base --lib store::tests::a_doc_a_recovery_skipped_is_given_no_version_again session::grouped_commit_tests::damaged_rows
          timed plant_skipped_doc_not_noted plant skipped-doc-not-noted \
            'k2-mpc-base/store::tests::a_doc_a_recovery_skipped_is_given_no_version_again' \
            crates/base/src/store/tests.rs 'row: no version' MPC_BETA_PLANT=skipped-doc-not-noted \
            -- tests -p k2-mpc-base --lib store::tests::a_doc_a_recovery_skipped_is_given_no_version_again session::grouped_commit_tests::damaged_rows
          timed plant_newest_not_from_changes plant newest-not-from-changes \
            'k2-mpc-base/session::grouped_commit_tests::damaged_rows::a_version_with_its_change_kept_is_never_called_lost' \
            crates/base/src/session/grouped_commit_tests/damaged_rows.rs 'row: after its last change' MPC_BETA_PLANT=newest-not-from-changes \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::damaged_rows
          # a removal list's entry that doesn't decode, and the file it names kept
          timed control_unread_removal control unread-removal -- tests -p k2-mpc-base --test chunked_versions an_unreadable_removal_entry_never_keeps_its_file
          timed plant_segments_not_swept_at_open plant segments-not-swept-at-open \
            'k2-mpc-base::chunked_versions/an_unreadable_removal_entry_never_keeps_its_file' \
            crates/base/tests/chunked_versions.rs 'row: the open deleted' MPC_CHUNK_PLANT=segments-not-swept-at-open \
            -- tests -p k2-mpc-base --test chunked_versions an_unreadable_removal_entry_never_keeps_its_file
          timed plant_unread_clock_refuses_the_catch_up plant unread-clock-refuses-the-catch-up \
            'k2-mpc-base/session::grouped_commit_tests::damaged_rows::a_tab_catches_up_whatever_became_of_who_made_a_change' \
            crates/base/src/session/grouped_commit_tests/damaged_rows.rs 'row: clocks, garbage: the tab is told' MPC_BETA_PLANT=unread-clock-refuses-the-catch-up \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::damaged_rows
          timed plant_unread_run_refuses_the_catch_up plant unread-run-refuses-the-catch-up \
            'k2-mpc-base/session::grouped_commit_tests::damaged_rows::a_tab_catches_up_whatever_became_of_who_made_a_change' \
            crates/base/src/session/grouped_commit_tests/damaged_rows.rs 'run: the tab is told' MPC_BETA_PLANT=unread-run-refuses-the-catch-up \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::damaged_rows
          timed plant_unread_run_stops_the_compaction plant unread-run-stops-the-compaction \
            'k2-mpc-base/session::grouped_commit_tests::damaged_rows::a_tab_catches_up_whatever_became_of_who_made_a_change' \
            crates/base/src/session/grouped_commit_tests/damaged_rows.rs ': the log is folded' MPC_BETA_PLANT=unread-run-stops-the-compaction \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::damaged_rows
          timed plant_unread_floor_shuts_the_store plant unread-floor-shuts-the-store \
            'k2-mpc-base/session::grouped_commit_tests::damaged_rows::keys_of_a_later_kit_keep_nothing_shut' \
            crates/base/src/session/grouped_commit_tests/damaged_rows.rs 'seq_floor/later = 9, after a stop: the store opens' MPC_BETA_PLANT=unread-floor-shuts-the-store \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::damaged_rows
          timed plant_unread_mark_shuts_the_store plant unread-mark-shuts-the-store \
            'k2-mpc-base/session::grouped_commit_tests::damaged_rows::keys_of_a_later_kit_keep_nothing_shut' \
            crates/base/src/session/grouped_commit_tests/damaged_rows.rs 'life/later = 9, after a stop: the store opens' MPC_BETA_PLANT=unread-mark-shuts-the-store \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::damaged_rows
          timed plant_unread_mark_shuts_the_doc plant unread-mark-shuts-the-doc \
            'k2-mpc-base/session::grouped_commit_tests::damaged_rows::keys_of_a_later_kit_keep_nothing_shut
             k2-mpc-base/session::grouped_commit_tests::damaged_rows::a_number_no_doc_can_have_never_starts_its_versions_again' \
            crates/base/src/session/grouped_commit_tests/damaged_rows.rs 'the doc it names: ' MPC_BETA_PLANT=unread-mark-shuts-the-doc \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::damaged_rows
          timed plant_person_row_as_before plant person-row-as-before \
            'k2-mpc-base/store::tests::person_writer_rows' \
            crates/base/src/store/tests.rs 'read by this kit' MPC_BETA_PLANT=person-row-as-before \
            -- tests -p k2-mpc-base --lib -E 'test(=store::tests::person_writer_rows)'
          timed control_cut_queue control cut-queue -- tests -p k2-mpc-base --lib session::cut_queue_tests
          timed plant_duty_ignored plant duty-ignored \
            'k2-mpc-base/session::cut_queue_tests::the_duty_gap_follows_a_measured_cut' \
            crates/base/src/session/cut_queue_tests.rs 'inside the gap' MPC_BETA_PLANT=duty-ignored \
            -- tests -p k2-mpc-base --lib session::cut_queue_tests
          timed plant_forced_waits_for_idle plant forced-waits-for-idle \
            'k2-mpc-base/session::cut_queue_tests::a_due_doc_is_queued_with_the_cadences_reason
             k2-mpc-base/session::cut_queue_tests::a_forced_cut_runs_while_editing_goes_on' \
            crates/base/src/session/cut_queue_tests.rs 'cut while not idle' MPC_BETA_PLANT=forced-waits-for-idle \
            -- tests -p k2-mpc-base --lib session::cut_queue_tests
          timed plant_idle_ignored plant idle-ignored \
            'k2-mpc-base/session::cut_queue_tests::a_due_doc_is_queued_with_the_cadences_reason
             k2-mpc-base/session::cut_queue_tests::the_queue_waits_for_idle' \
            crates/base/src/session/cut_queue_tests.rs 'row:' MPC_BETA_PLANT=idle-ignored \
            -- tests -p k2-mpc-base --lib session::cut_queue_tests
          timed plant_queue_runs_two plant queue-runs-two \
            'k2-mpc-base/session::cut_queue_tests::the_queue_hands_out_one_cut_at_a_time' \
            crates/base/src/session/cut_queue_tests.rs 'no second cut' MPC_BETA_PLANT=queue-runs-two \
            -- tests -p k2-mpc-base --lib session::cut_queue_tests
          timed plant_refused_dropped plant refused-dropped \
            'k2-mpc-base/session::cut_queue_tests::a_refused_cut_stays_queued_and_is_retried' \
            crates/base/src/session/cut_queue_tests.rs 'stays queued' MPC_BETA_PLANT=refused-dropped \
            -- tests -p k2-mpc-base --lib session::cut_queue_tests
          timed control_native_exits control native-exits -- tests -p k2-mpc-base --lib errors::tests
          timed plant_native_exit_drift plant native-exit-drift \
            'k2-mpc-base/errors::tests::every_variant_maps_to_a_live_id_with_its_exit
             k2-mpc-base/errors::tests::native_refusals_exit_as_their_standard_twins' \
            crates/base/src/errors/tests.rs 'MPC-E721' MPC_BETA_PLANT=native-exit-drift \
            -- tests -p k2-mpc-base --lib errors::tests
          timed control_memory_release control memory-release -- tests -p k2-mpc-base --lib memory::tests
          timed plant_release_skipped plant release-skipped \
            'k2-mpc-base/memory::tests::freed_memory_leaves_the_process' \
            crates/base/src/memory.rs 'the freed memory left the process' MPC_BETA_PLANT=release-skipped \
            -- tests -p k2-mpc-base --lib memory::tests
          # undo --steps N as one change (undo spec v1.15; MPC_BETA_PLANT, the kit's lib):
          # session/undo_atomic_tests.rs, each plant alone over its module. A request's steps
          # committed one change each fails the one-change asserts (and the differential row's,
          # which sees no insertion a later step deleted left out); the merge dropping a hunk fails
          # the comparison with the steps one by one, and giving one restored character a wrong
          # root fails it and the first row's roots; the provenance map indexing a change hunk by
          # hunk fails I1 in its own row
          timed control_undo_atomic control undo-atomic -- tests -p k2-mpc-base --lib session::undo_atomic_tests
          timed plant_steps_applied_separately plant steps-applied-separately \
            'k2-mpc-base/session::undo_atomic_tests::undo_and_redo_steps_are_one_change
             k2-mpc-base/session::undo_atomic_tests::merged_change_matches_steps_one_by_one
             k2-mpc-base/session::undo_atomic_tests::a_request_over_a_pre_format_5_revert_is_one_change' \
            crates/base/src/session/undo_atomic_tests.rs 'one change' MPC_BETA_PLANT=steps-applied-separately \
            -- tests -p k2-mpc-base --lib session::undo_atomic_tests
          timed plant_merge_drops_hunk plant merge-drops-hunk \
            'k2-mpc-base/session::undo_atomic_tests::merged_change_matches_steps_one_by_one' \
            crates/base/src/session/undo_atomic_tests.rs 'differs from the steps one by one' MPC_BETA_PLANT=merge-drops-hunk \
            -- tests -p k2-mpc-base --lib session::undo_atomic_tests
          timed plant_merge_wrong_root plant merge-wrong-root \
            'k2-mpc-base/session::undo_atomic_tests::undo_and_redo_steps_are_one_change
             k2-mpc-base/session::undo_atomic_tests::merged_change_matches_steps_one_by_one
             k2-mpc-base/session::undo_atomic_tests::a_request_over_a_pre_format_5_revert_is_one_change' \
            crates/base/src/session/undo_atomic_tests.rs 'differs' MPC_BETA_PLANT=merge-wrong-root \
            -- tests -p k2-mpc-base --lib session::undo_atomic_tests
          timed control_prov control prov -- tests -p k2-mpc-base --lib session::prov::tests
          timed plant_apply_runs_insert_before_remove plant apply-runs-insert-before-remove \
            'k2-mpc-base/session::prov::tests::a_change_moving_a_root_right_keeps_i1' \
            crates/base/src/session/prov.rs 'I1' MPC_BETA_PLANT=apply-runs-insert-before-remove \
            -- tests -p k2-mpc-base --lib session::prov::tests
          # the live size limit (Pack::max_file_bytes; MPC_BETA_PLANT, the kit's lib):
          # session/live_cap_tests.rs, each plant alone over its module. The check bypassed fails
          # every row that asserts a refusal past the cap (each write path, the fills, the doc
          # over the cap); the size counted as the text alone fails the CRLF rows with a BOM; a doc
          # at exactly the cap counted as past it fails the rows that land at exactly the cap
          timed control_live_cap control live-cap -- tests -p k2-mpc-base --lib session::live_cap_tests
          timed plant_live_cap_skipped plant live-cap-skipped \
            'k2-mpc-base/session::live_cap_tests::lf_a_change_one_byte_over_the_cap_is_refused
             k2-mpc-base/session::live_cap_tests::crlf_bom_a_change_one_byte_over_the_cap_is_refused
             k2-mpc-base/session::live_cap_tests::lf_filled_to_the_cap_reopens_live_with_its_file_at_the_cap
             k2-mpc-base/session::live_cap_tests::crlf_bom_filled_to_the_cap_reopens_live_with_its_file_at_the_cap
             k2-mpc-base/session::live_cap_tests::edit_at_base_past_the_cap_is_refused
             k2-mpc-base/session::live_cap_tests::an_agent_verb_past_the_cap_is_refused
             k2-mpc-base/session::live_cap_tests::a_write_base_merge_past_the_cap_is_refused
             k2-mpc-base/session::live_cap_tests::an_undo_past_the_cap_is_refused
             k2-mpc-base/session::live_cap_tests::a_doc_over_the_cap_keeps_what_it_holds_and_can_shrink' \
            crates/base/src/session/live_cap_tests.rs 'refused past the cap' MPC_BETA_PLANT=live-cap-skipped \
            -- tests -p k2-mpc-base --lib session::live_cap_tests
          timed plant_live_cap_measures_text plant live-cap-measures-text \
            'k2-mpc-base/session::live_cap_tests::crlf_bom_a_change_one_byte_over_the_cap_is_refused
             k2-mpc-base/session::live_cap_tests::crlf_bom_filled_to_the_cap_reopens_live_with_its_file_at_the_cap' \
            crates/base/src/session/live_cap_tests.rs 'refused past the cap' MPC_BETA_PLANT=live-cap-measures-text \
            -- tests -p k2-mpc-base --lib session::live_cap_tests
          timed plant_live_cap_at_the_cap_refused plant live-cap-at-the-cap-refused \
            'k2-mpc-base/session::live_cap_tests::lf_a_change_to_exactly_the_cap_is_applied
             k2-mpc-base/session::live_cap_tests::crlf_bom_a_change_to_exactly_the_cap_is_applied
             k2-mpc-base/session::live_cap_tests::lf_filled_to_the_cap_reopens_live_with_its_file_at_the_cap
             k2-mpc-base/session::live_cap_tests::crlf_bom_filled_to_the_cap_reopens_live_with_its_file_at_the_cap' \
            crates/base/src/session/live_cap_tests.rs 'exactly the cap' MPC_BETA_PLANT=live-cap-at-the-cap-refused \
            -- tests -p k2-mpc-base --lib session::live_cap_tests
          # the native Beta's plants with the engine (MPC_BETA_PLANT, the kit's lib with the native
          # engine), each alone over its rows' module. Over its module a plant fails the rows its
          # docs name at their own assertions; five (salt-per-call, tick-skips-queue,
          # cut-due-check-skipped, unload-skips-cut, create-ignores-engine) also break other rows'
          # setup or controls (a doc that can't load, nothing queued), so they run over their
          # named rows alone
          timed control_beta_native control beta-native -- tests -p k2-mpc-base --features native --lib session::native_beta_tests
          timed plant_beta_gate_open plant beta-gate-open \
            'k2-mpc-base/session::native_beta_tests::beta_off_refuses_a_native_create_e167' \
            crates/base/src/session/native_beta_tests.rs 'Beta off is refused' MPC_BETA_PLANT=beta-gate-open \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests
          timed plant_beta_limits_changed plant beta-limits-changed \
            'k2-mpc-base/session::native_beta_tests::a_native_docs_live_text_is_capped
             k2-mpc-base/session::native_beta_tests::native_docs_open_with_the_engines_default_limits' \
            crates/base/src/session/native_beta_tests.rs 'row' MPC_BETA_PLANT=beta-limits-changed \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests
          timed plant_cadence_not_taken plant cadence-not-taken \
            'k2-mpc-base/session::native_beta_tests::a_hosts_cut_cadence_reaches_its_native_docs' \
            crates/base/src/session/native_beta_tests.rs 'host'\''s cadence' MPC_BETA_PLANT=cadence-not-taken \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests
          timed plant_native_commit_drops_writers plant native-commit-drops-writers \
            'k2-mpc-base/session::native_beta_tests::person_writer_rows_ride_the_commit
             k2-mpc-base/session::native_beta_tests::connection_ids::the_marks_level_off_over_a_year | crates/base/src/session/native_beta_tests/connection_ids.rs | the marks after a year' \
            crates/base/src/session/native_beta_tests.rs 'landed with its first change' MPC_BETA_PLANT=native-commit-drops-writers \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests
          timed plant_replica_stores_engine_state plant replica-stores-engine-state \
            'k2-mpc-base/session::native_beta_tests::outside_saves_merge_through_a_text_replica
             k2-mpc-base/session::native_beta_tests::unrecorded_saves::a_live_docs_write_back_never_goes_over_an_unmerged_save | crates/base/src/session/native_beta_tests/unrecorded_saves.rs | the save is merged
             k2-mpc-base/session::native_beta_tests::unrecorded_saves::a_purge_never_takes_an_unmerged_save_for_the_synced_bytes | crates/base/src/session/native_beta_tests/unrecorded_saves.rs | the save survives the purge' \
            crates/base/src/session/native_beta_tests.rs 'synced state is its texts' MPC_BETA_PLANT=replica-stores-engine-state \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests
          timed plant_yjs_decoded_as_native plant yjs-decoded-as-native \
            'k2-mpc-base/session::native_beta_tests::sync_bytes_never_reach_a_native_doc' \
            crates/base/src/session/native_beta_tests.rs 'a Yjs vector' MPC_BETA_PLANT=yjs-decoded-as-native \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests
          timed plant_text_cap_off plant text-cap-off \
            'k2-mpc-base/session::native_beta_tests::a_native_docs_live_text_is_capped' \
            crates/base/src/session/native_beta_tests.rs 'the cap'\''s own refusal' MPC_BETA_PLANT=text-cap-off \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests
          timed plant_cap_code_borrowed plant cap-code-borrowed \
            'k2-mpc-base/session::native_beta_tests::a_native_docs_live_text_is_capped' \
            crates/base/src/session/native_beta_tests.rs 'the cap'\''s own refusal' MPC_BETA_PLANT=cap-code-borrowed \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests
          timed plant_salt_per_call plant salt-per-call \
            'k2-mpc-base/session::native_beta_tests::a_hosts_keys_follow_the_doc_by_its_store_salt_and_id' \
            crates/base/src/session/native_beta_tests.rs 'one salt for the store'\''s docs' MPC_BETA_PLANT=salt-per-call \
            -- tests -p k2-mpc-base --features native --lib -E 'test(=session::native_beta_tests::a_hosts_keys_follow_the_doc_by_its_store_salt_and_id)'
          timed plant_tick_skips_queue plant tick-skips-queue \
            'k2-mpc-base/session::native_beta_tests::a_native_doc_is_cut_through_its_session_at_its_cadence
             k2-mpc-base/session::native_beta_tests::a_cut_native_doc_reopens_from_its_checkpoint_and_a_short_tail' \
            crates/base/src/session/native_beta_tests.rs 'row' MPC_BETA_PLANT=tick-skips-queue \
            -- tests -p k2-mpc-base --features native --lib -E 'test(=session::native_beta_tests::a_native_doc_is_cut_through_its_session_at_its_cadence) | test(=session::native_beta_tests::a_cut_native_doc_reopens_from_its_checkpoint_and_a_short_tail)'
          timed plant_unload_skips_cut plant unload-skips-cut \
            'k2-mpc-base/session::native_beta_tests::a_clean_unload_cuts_a_native_doc' \
            crates/base/src/session/native_beta_tests.rs 'the unload cut the doc' MPC_BETA_PLANT=unload-skips-cut \
            -- tests -p k2-mpc-base --features native --lib -E 'test(=session::native_beta_tests::a_clean_unload_cuts_a_native_doc)'
          timed plant_cut_due_check_skipped plant cut-due-check-skipped \
            'k2-mpc-base/session::native_beta_tests::a_native_doc_is_cut_through_its_session_at_its_cadence
             k2-mpc-base/session::native_beta_tests::a_cut_native_doc_reopens_from_its_checkpoint_and_a_short_tail' \
            crates/base/src/session/native_beta_tests.rs 'row' MPC_BETA_PLANT=cut-due-check-skipped \
            -- tests -p k2-mpc-base --features native --lib -E 'test(=session::native_beta_tests::a_native_doc_is_cut_through_its_session_at_its_cadence) | test(=session::native_beta_tests::a_cut_native_doc_reopens_from_its_checkpoint_and_a_short_tail)'
          timed plant_close_skips_cut plant close-skips-cut \
            'k2-mpc-base/session::native_beta_tests::a_host_release_runs_after_a_hosts_close_cut
             k2-mpc-base/session::native_beta_tests::a_hosts_close_cuts_a_native_doc' \
            crates/base/src/session/native_beta_tests.rs 'row' MPC_BETA_PLANT=close-skips-cut \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests
          timed plant_copy_via_yrs plant copy-via-yrs \
            'k2-mpc-base/session::native_beta_tests::the_blame_check_copies_on_the_docs_engine' \
            crates/base/src/session/native_beta_tests.rs 'a sampled blame' MPC_BETA_PLANT=copy-via-yrs \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::the_blame_check_copies_on_the_docs_engine
          # a native doc's failed store commit: keeping the doc
          # as the failure left it fails the row at the next edit (its records pending out of
          # step with the store are refused, and only then reloaded)
          timed plant_native_commit_skips_recover plant native-commit-skips-recover \
            'k2-mpc-base/session::native_beta_tests::a_failed_native_commit_reloads_the_doc_from_its_store' \
            crates/base/src/session/native_beta_tests.rs 'the next edit commits' MPC_BETA_PLANT=native-commit-skips-recover \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::a_failed_native_commit_reloads_the_doc_from_its_store
          # a native commit naming a generation other than the store's: each append's
          # check skipped fails the stale-generation row at its refusal; the adapter's check of
          # the generation a commit wrote skipped fails the out-of-step row at its refusal
          timed control_native_stale control native-stale -- tests -p k2-mpc-base --features native --lib store::native_purge_tests
          timed plant_native_append_ignores_gen plant native-append-ignores-gen \
            'k2-mpc-base/store::native_purge_tests::a_native_commit_on_a_stale_generation_is_refused' \
            crates/base/src/store/native_purge_tests.rs 'a commit naming a stale generation is refused' MPC_BETA_PLANT=native-append-ignores-gen \
            -- tests -p k2-mpc-base --features native --lib store::native_purge_tests
          timed plant_committed_count_unchecked plant committed-count-unchecked \
            'k2-mpc-base/store::native_purge_tests::an_out_of_step_commit_is_refused_by_the_doc' \
            crates/base/src/store/native_purge_tests.rs 'refused, out of step' MPC_BETA_PLANT=committed-count-unchecked \
            -- tests -p k2-mpc-base --features native --lib store::native_purge_tests
          timed plant_create_ignores_engine plant create-ignores-engine \
            'k2-mpc-base/session::native_beta_tests::the_engine_is_chosen_only_at_create' \
            crates/base/src/session/native_beta_tests.rs 'the doc is stamped with the engine asked for at its create' MPC_BETA_PLANT=create-ignores-engine \
            -- tests -p k2-mpc-base --features native --lib -E 'test(=session::native_beta_tests::the_engine_is_chosen_only_at_create)'
          # an erasure's owner taken by the position from before it removed the erased person's
          # connections: over its named row alone (the row whose erased person joined first and
          # no one after the owner stops at that position instead, out of range)
          timed plant_erasure_stale_member_index plant erasure-stale-member-index \
            'k2-mpc-base/session::native_beta_tests::an_erasure_is_logged_under_the_owner_who_erased' \
            crates/base/src/session/native_beta_tests.rs 'names the owner who erased' MPC_BETA_PLANT=erasure-stale-member-index \
            -- tests -p k2-mpc-base --features native --lib -E 'test(=session::native_beta_tests::an_erasure_is_logged_under_the_owner_who_erased)'
          timed control_native_tier0 control native-tier0 -- tests -p k2-mpc-base --features native --lib session::native_
          timed plant_native_demotes plant native-demotes \
            'k2-mpc-base/session::native_beta_tests::a_native_doc_neither_demotes_nor_promotes
             k2-mpc-base/session::native_writer_seq_tests::writers_after_a_refused_native_demote_or_promote_take_only_new_seqs' \
            crates/base/src/session/ 'a native doc'\''s demot' MPC_BETA_PLANT=native-demotes \
            -- tests -p k2-mpc-base --features native --lib session::native_
          timed plant_native_promotes plant native-promotes \
            'k2-mpc-base/session::native_beta_tests::a_native_doc_neither_demotes_nor_promotes
             k2-mpc-base/session::native_writer_seq_tests::writers_after_a_refused_native_demote_or_promote_take_only_new_seqs' \
            crates/base/src/session/ 'promot' MPC_BETA_PLANT=native-promotes \
            -- tests -p k2-mpc-base --features native --lib session::native_
          # the native cut's deletes (store/native_cut.rs): with retain_in, a page buffer copied
          # per deleted row and more; caught at the page-buffer bound alone
          timed control_native_cut_pages control native-cut-pages -- tests -p k2-mpc-base --features native --test native_cut_pages
          timed plant_cut_uses_retain plant planted-cut-uses-retain \
            'k2-mpc-base::native_cut_pages/a_native_cut_allocates_at_most_a_page_buffer_per_record_it_drops' \
            crates/base/tests/native_cut_pages.rs 'page buffer per record' \
            -- tests -p k2-mpc-base --features planted-cut-uses-retain --test native_cut_pages
          # the worst gap between two native cuts, a never-idle host's (tests/native_worst_gap.rs):
          # a forced cut that waits for idle never comes, caught at the row's gap assert alone
          timed control_native_worst_gap control native-worst-gap -- tests -p k2-mpc-base --features native --test native_worst_gap
          timed plant_forced_waits_for_idle_worst_gap plant forced-waits-for-idle-worst-gap \
            'k2-mpc-base::native_worst_gap/a_native_docs_worst_gap_stays_within_the_memory_bar' \
            crates/base/tests/native_worst_gap.rs 'a forced cut came within' \
            -- tests -p k2-mpc-base --features planted-forced-waits-for-idle --test native_worst_gap
          # the agent-result plants (differential::ErgoMutant, MPC_ERGO_MUTANT): each fails the rows
          # of tests/agent_results.rs that read what it breaks, at their own assertions. The
          # result written though not asked for changes every row's text, so its run is the one
          # row that holds text the default
          timed control_agent_results control agent-results -- tests -p k2-mpc-base --test agent_results
          timed plant_refusal_dropped plant refusal-dropped \
            'k2-mpc-base::agent_results/pack_refusal_has_report
             k2-mpc-base::agent_results/pack_refusal_stopgap_parses
             k2-mpc-base::agent_results/result_of_a_refusal' \
            crates/base/tests/agent_results.rs "a pack's refusal is a report" MPC_ERGO_MUTANT=refusal-dropped \
            -- tests -p k2-mpc-base --test agent_results
          timed plant_units_drop_address plant units-drop-address \
            'k2-mpc-base::agent_results/result_of_an_edit
             k2-mpc-base::agent_results/changed_units_by_address' \
            crates/base/tests/agent_results.rs 'the changed units, by address' MPC_ERGO_MUTANT=units-drop-address \
            -- tests -p k2-mpc-base --test agent_results
          timed plant_envelope_drops_base plant envelope-drops-base \
            'k2-mpc-base::agent_results/result_of_an_edit
             k2-mpc-base::agent_results/result_version_base
             k2-mpc-base::agent_results/result_of_a_refusal' \
            crates/base/tests/agent_results.rs 'version.base: the version computed on' MPC_ERGO_MUTANT=envelope-drops-base \
            -- tests -p k2-mpc-base --test agent_results
          timed plant_data_spec_dropped plant data-spec-dropped \
            'k2-mpc-base::agent_results/result_of_a_typed_read' \
            crates/base/tests/agent_results.rs 'the typed data names its shape' MPC_ERGO_MUTANT=data-spec-dropped \
            -- tests -p k2-mpc-base --test agent_results
          timed plant_json_leaks_to_text plant json-leaks-to-text \
            'k2-mpc-base::agent_results/text_unchanged_with_json_off' \
            crates/base/tests/agent_results.rs 'text stays the default' MPC_ERGO_MUTANT=json-leaks-to-text \
            -- tests -p k2-mpc-base --test agent_results text_unchanged_with_json_off
          timed plant_next_call_dropped_in_text plant next-call-dropped-in-text \
            'k2-mpc-base::agent_results/paged_read_next_call_in_text' \
            crates/base/tests/agent_results.rs 'the next call, in text' MPC_ERGO_MUTANT=next-call-dropped-in-text \
            -- tests -p k2-mpc-base --test agent_results
          # the view plants (differential::ErgoMutant, MPC_ERGO_MUTANT): each fails the rows of
          # tests/view_address.rs that read what it breaks, at their own assertions
          timed control_view_address control view-address -- tests -p k2-mpc-base --test view_address
          timed plant_view_dropped plant view-dropped \
            'k2-mpc-base::view_address/edit_result_has_view
             k2-mpc-base::view_address/view_is_the_presence
             k2-mpc-base::view_address/view_on_delete
             k2-mpc-base::view_address/view_3d_is_the_unit
             k2-mpc-base::view_address/view_never_moves_a_person
             k2-mpc-base::view_address/view_time
             k2-mpc-base::view_address/view_address_is_grammar
             k2-mpc-base::view_address/view_text_lines
             k2-mpc-base::view_address/view_markdown_section
             k2-mpc-base::view_address/view_host_run
             k2-mpc-base::view_address/known_limits_of_the_view
             k2-mpc-base::view_address/view_multi_step_undo' \
            crates/base/tests/view_address.rs '' MPC_ERGO_MUTANT=view-dropped \
            -- tests -p k2-mpc-base --test view_address
          timed plant_view_first_container plant view-first-container \
            'k2-mpc-base::view_address/view_is_the_presence' \
            crates/base/tests/view_address.rs 'the view is the presence' MPC_ERGO_MUTANT=view-first-container \
            -- tests -p k2-mpc-base --test view_address
          timed plant_view_deleted_live plant view-deleted-live \
            'k2-mpc-base::view_address/view_on_delete' \
            crates/base/tests/view_address.rs 'a deleted unit is not live' MPC_ERGO_MUTANT=view-deleted-live \
            -- tests -p k2-mpc-base --test view_address
          timed plant_view_moves_person plant view-moves-person \
            'k2-mpc-base::view_address/view_never_moves_a_person' \
            crates/base/tests/view_address.rs "a person's view never moves" MPC_ERGO_MUTANT=view-moves-person \
            -- tests -p k2-mpc-base --test view_address
          timed plant_view_section_outer plant view-section-outer \
            'k2-mpc-base::view_address/view_markdown_section
             k2-mpc-base::view_address/view_host_run' \
            crates/base/tests/view_address.rs '' MPC_ERGO_MUTANT=view-section-outer \
            -- tests -p k2-mpc-base --test view_address
          timed plant_view_address_unchecked plant view-address-unchecked \
            'k2-mpc-base::view_address/view_address_is_grammar' \
            crates/base/tests/view_address.rs 'a view address the grammar refuses is left out' MPC_ERGO_MUTANT=view-address-unchecked \
            -- tests -p k2-mpc-base --test view_address
          # the tier-0 verb path's plants (differential::Tier0VerbMutant, MPC_T0V_MUTANT): each
          # fails the rows of tests/tier0_verbs.rs that read what it breaks, at their own
          # assertions
          timed control_tier0_verbs control tier0-verbs -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_applier_off_by_one plant t0v-applier-off-by-one \
            'k2-mpc-base::tier0_verbs/copy_exact
             k2-mpc-base::tier0_verbs/dry_run_matches_real' \
            crates/base/tests/tier0_verbs.rs "the bytes outside the spans are the input's" MPC_T0V_MUTANT=applier-off-by-one \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_plan_unchecked plant t0v-plan-unchecked \
            'k2-mpc-base::tier0_verbs/plan_checked' \
            crates/base/tests/tier0_verbs.rs 'is refused as a bad plan (E725)' MPC_T0V_MUTANT=plan-unchecked \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_stray_unchecked plant t0v-stray-unchecked \
            'k2-mpc-base::tier0_verbs/strayed_refused' \
            crates/base/tests/tier0_verbs.rs "a neighbour's change refuses E726" MPC_T0V_MUTANT=stray-unchecked \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_output_index_skipped plant t0v-output-index-skipped \
            'k2-mpc-base::tier0_verbs/output_checked' \
            crates/base/tests/tier0_verbs.rs 'an output the index refuses gives E727' MPC_T0V_MUTANT=output-index-skipped \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_units_from_plan plant t0v-units-from-plan \
            'k2-mpc-base::tier0_verbs/units_from_index
             k2-mpc-base::tier0_verbs/dry_run_matches_real' \
            crates/base/tests/tier0_verbs.rs "the changed units are the index diff's" MPC_T0V_MUTANT=units-from-plan \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_lease_only_ignored plant t0v-lease-only-ignored \
            'k2-mpc-base::tier0_verbs/lease_only' \
            crates/base/tests/tier0_verbs.rs "without the caller's own lease, E718" MPC_T0V_MUTANT=lease-only-ignored \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_verb_not_recorded_blob plant t0v-verb-not-recorded-blob \
            'k2-mpc-base::tier0_verbs/verb_recorded
             k2-mpc-base::tier0_verbs/verb_log_stored_and_read_back | crates/base/tests/tier0_verbs.rs | the log is stored and reads back
             k2-mpc-base::tier0_verbs/verb_log_purge_removes | crates/base/tests/tier0_verbs.rs | a purge leaves no verb-log argument behind
             k2-mpc-base::tier0_verbs/verb_log_erasure_removes | crates/base/tests/tier0_verbs.rs | leaves no verb-log argument of their versions behind' \
            crates/base/tests/tier0_verbs.rs "the verb's record holds" MPC_T0V_MUTANT=verb-not-recorded-blob \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_commit_without_recheck plant t0v-commit-without-recheck \
            'k2-mpc-base::tier0_verbs/head_moved_mid_plan' \
            crates/base/tests/tier0_verbs.rs 'one more plan, then stale (E110)' MPC_T0V_MUTANT=commit-without-recheck \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_claim_unchecked plant t0v-claim-unchecked \
            'k2-mpc-base::tier0_verbs/claims_respected' \
            crates/base/tests/tier0_verbs.rs 'refuses E301' MPC_T0V_MUTANT=claim-unchecked \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_merge_note_missing plant t0v-merge-note-missing \
            'k2-mpc-base::tier0_verbs/merge_bound_shown' \
            crates/base/tests/tier0_verbs.rs 'merge_over_bound on a verb over the bound' MPC_T0V_MUTANT=merge-note-missing \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_commits plant t0v-commits \
            'k2-mpc-base::tier0_verbs/dry_run_matches_real
             k2-mpc-base::tier0_verbs/dry_run_leaves_no_trace
             k2-mpc-base::tier0_verbs/dry_run_pack_is_pure
             k2-mpc-base::tier0_verbs/expect_takes_the_previewed_digest
             k2-mpc-base::tier0_verbs/view_on_blob_doc
             k2-mpc-base::tier0_verbs/verb_word
             k2-mpc-base::tier0_verbs/verbs_only_admits_verbs' \
            crates/base/tests/tier0_verbs.rs 'a dry run commits nothing' MPC_T0V_MUTANT=commits \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_takes_lease plant t0v-takes-lease \
            'k2-mpc-base::tier0_verbs/dry_run_leaves_no_trace' \
            crates/base/tests/tier0_verbs.rs 'a dry run takes no lease' MPC_T0V_MUTANT=takes-lease \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_charges_rate plant t0v-charges-rate \
            'k2-mpc-base::tier0_verbs/dry_run_leaves_no_trace' \
            crates/base/tests/tier0_verbs.rs 'a dry run is charged as a read' MPC_T0V_MUTANT=charges-rate \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_moves_presence plant t0v-moves-presence \
            'k2-mpc-base::tier0_verbs/dry_run_leaves_no_trace' \
            crates/base/tests/tier0_verbs.rs 'a dry run moves no presence' MPC_T0V_MUTANT=moves-presence \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_stores_index plant t0v-stores-index \
            'k2-mpc-base::tier0_verbs/dry_run_leaves_no_trace' \
            crates/base/tests/tier0_verbs.rs 'a dry run emits no event' MPC_T0V_MUTANT=stores-index \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_leaves_put plant t0v-leaves-put \
            'k2-mpc-base::tier0_verbs/dry_run_leaves_no_trace' \
            crates/base/tests/tier0_verbs.rs 'a dry run leaves no open put' MPC_T0V_MUTANT=leaves-put \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_writes_back plant t0v-writes-back \
            'k2-mpc-base::tier0_verbs/dry_run_leaves_no_trace' \
            crates/base/tests/tier0_verbs.rs 'a dry run leaves the file as it was' MPC_T0V_MUTANT=writes-back \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_skips_guards plant t0v-skips-guards \
            'k2-mpc-base::tier0_verbs/dry_run_refuses_alike' \
            crates/base/tests/tier0_verbs.rs 'the dry run refuses as the real run does' MPC_T0V_MUTANT=skips-guards \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_pack_impure plant t0v-pack-impure \
            'k2-mpc-base::tier0_verbs/dry_run_pack_is_pure' \
            crates/base/tests/tier0_verbs.rs 'the pack is pure' MPC_T0V_MUTANT=pack-impure \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_registry_unchecked plant t0v-registry-unchecked \
            'k2-mpc-base::tier0_verbs/registry_rules
             k2-mpc-base::tier0_verbs/verb_word' \
            crates/base/tests/tier0_verbs.rs 'the registry refuses each bad pack' MPC_T0V_MUTANT=registry-unchecked \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_verb_kept_on_erase plant t0v-verb-kept-on-erase \
            'k2-mpc-base::tier0_verbs/verb_recorded' \
            crates/base/tests/tier0_verbs.rs "the verb's record holds" MPC_T0V_MUTANT=verb-kept-on-erase \
            -- tests -p k2-mpc-base --test tier0_verbs
          # the verb log of a version (store/verb_logs.rs): stored and read back, gone with a
          # purge, an erasure, retention, and at the open when its version is gone
          timed plant_t0v_verb_log_not_stored plant t0v-verb-log-not-stored \
            'k2-mpc-base::tier0_verbs/verb_log_stored_and_read_back
             k2-mpc-base::tier0_verbs/verb_log_purge_removes | crates/base/tests/tier0_verbs.rs | a purge leaves no verb-log argument behind
             k2-mpc-base::tier0_verbs/verb_log_erasure_removes | crates/base/tests/tier0_verbs.rs | leaves no verb-log argument of their versions behind' \
            crates/base/tests/tier0_verbs.rs 'the log is stored and reads back' MPC_T0V_MUTANT=verb-log-not-stored \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_verb_log_kept_on_purge plant t0v-verb-log-kept-on-purge \
            'k2-mpc-base::tier0_verbs/verb_log_purge_removes' \
            crates/base/tests/tier0_verbs.rs 'a purge leaves no verb-log argument behind' MPC_T0V_MUTANT=verb-log-kept-on-purge \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_verb_log_kept_on_erase plant t0v-verb-log-kept-on-erase \
            'k2-mpc-base::tier0_verbs/verb_log_erasure_removes' \
            crates/base/tests/tier0_verbs.rs 'leaves no verb-log argument of their versions behind' MPC_T0V_MUTANT=verb-log-kept-on-erase \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed control_store_verb_logs control store-verb-logs -- tests -p k2-mpc-base --lib store::verb_logs
          timed plant_t0v_verb_log_kept_on_delete plant t0v-verb-log-kept-on-delete \
            'k2-mpc-base/store::verb_logs::tests::verb_log_retention_and_open' \
            crates/base/src/store/verb_logs.rs "row: retention removes the version's verb log with it" MPC_T0V_MUTANT=verb-log-kept-on-delete \
            -- tests -p k2-mpc-base --lib store::verb_logs
          timed plant_t0v_verb_log_stale_kept plant t0v-verb-log-stale-kept \
            'k2-mpc-base/store::verb_logs::tests::verb_log_retention_and_open' \
            crates/base/src/store/verb_logs.rs 'row: an open removes a log whose version is gone' MPC_T0V_MUTANT=verb-log-stale-kept \
            -- tests -p k2-mpc-base --lib store::verb_logs
          timed plant_t0v_version_made_hidden plant t0v-version-made-hidden \
            'k2-mpc-base::tier0_verbs/verb_version_event' \
            crates/base/tests/tier0_verbs.rs "a verb's version is told as a write's" MPC_T0V_MUTANT=version-made-hidden \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_next_page_dropped plant t0v-next-page-dropped \
            'k2-mpc-base::tier0_verbs/next_page_on_blob_doc' \
            crates/base/tests/tier0_verbs.rs 'the next call, in text and as data' MPC_T0V_MUTANT=next-page-dropped \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_view_first_node plant t0v-view-first-node \
            'k2-mpc-base::tier0_verbs/view_on_blob_doc' \
            crates/base/tests/tier0_verbs.rs "the view is the last changed node's place" MPC_T0V_MUTANT=view-first-node \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_seed_without_carry plant t0v-seed-without-carry \
            'k2-mpc-base::tier0_verbs/seeded_index_is_the_jobs' \
            crates/base/tests/tier0_verbs.rs 'the seeded index is the job' MPC_T0V_MUTANT=seed-without-carry \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_seed_skipped plant t0v-seed-skipped \
            'k2-mpc-base::tier0_verbs/seeded_index_is_the_jobs
             k2-mpc-base::tier0_verbs/next_verb_needs_no_job' \
            crates/base/tests/tier0_verbs.rs 'the seeded index' MPC_T0V_MUTANT=seed-skipped \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_word_dropped plant t0v-word-dropped \
            'k2-mpc-base::tier0_verbs/verb_word' \
            crates/base/tests/tier0_verbs.rs 'the word is in capabilities and in the result' MPC_T0V_MUTANT=word-dropped \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_verbs_only_check_in_verb_path plant t0v-verbs-only-check-in-verb-path \
            'k2-mpc-base::tier0_verbs/verbs_only_admits_verbs' \
            crates/base/tests/tier0_verbs.rs 'its verb lands' MPC_T0V_MUTANT=verbs-only-check-in-verb-path \
            -- tests -p k2-mpc-base --test tier0_verbs
          # the reads across an outside save (tests/tier0_outside.rs): each plant alone
          timed control_tier0_outside control tier0-outside -- tests -p k2-mpc-base --test tier0_outside
          timed plant_t0o_reuse_reads_attached plant t0o-reuse-reads-attached \
            'k2-mpc-base::tier0_outside/outside_reuse_save
             k2-mpc-base::tier0_outside/outside_stored_state_matches_read
             k2-mpc-base::tier0_outside/outside_minted_keys_stored_matches_read' \
            crates/base/tests/tier0_outside.rs 'a reused key reads in doubt' MPC_T0V_MUTANT=reuse-reads-attached \
            -- tests -p k2-mpc-base --test tier0_outside
          timed plant_t0o_judge_against_fingerprint plant t0o-judge-against-fingerprint \
            'k2-mpc-base::tier0_outside/outside_two_honest_edits
             k2-mpc-base::tier0_outside/outside_stored_state_matches_read' \
            crates/base/tests/tier0_outside.rs 'read no doubt' MPC_T0V_MUTANT=judge-against-fingerprint \
            -- tests -p k2-mpc-base --test tier0_outside
          timed plant_t0o_keys_kept_uncounted plant t0o-keys-kept-uncounted \
            'k2-mpc-base::tier0_outside/outside_churn_save' \
            crates/base/tests/tier0_outside.rs 'keys_kept 0 of 3' MPC_T0V_MUTANT=keys-kept-uncounted \
            -- tests -p k2-mpc-base --test tier0_outside
          timed plant_t0o_blame_label_missing plant t0o-blame-label-missing \
            'k2-mpc-base::tier0_outside/outside_kit_write_between' \
            crates/base/tests/tier0_outside.rs 'labels the rows that end on an outside save' MPC_T0V_MUTANT=blame-label-missing \
            -- tests -p k2-mpc-base --test tier0_outside
          timed plant_t0o_reissues_answered plant t0o-reissues-answered \
            'k2-mpc-base::tier0_outside/outside_reissues_refuses' \
            crates/base/tests/tier0_outside.rs 'refuses E722' MPC_T0V_MUTANT=reissues-answered \
            -- tests -p k2-mpc-base --test tier0_outside
          timed plant_t0o_stored_judge_by_fingerprint plant t0o-stored-judge-by-fingerprint \
            'k2-mpc-base::tier0_outside/outside_stored_state_matches_read
             k2-mpc-base::tier0_outside/outside_minted_keys_stored_matches_read' \
            crates/base/tests/tier0_outside.rs "the recorded state (and its event) is the read's" MPC_T0V_MUTANT=stored-judge-by-fingerprint \
            -- tests -p k2-mpc-base --test tier0_outside
          timed plant_t0o_stored_skips_unminted plant t0o-stored-skips-unminted \
            'k2-mpc-base::tier0_outside/outside_minted_keys_stored_matches_read' \
            crates/base/tests/tier0_outside.rs 'across a version whose keys were never recorded' MPC_T0V_MUTANT=stored-skips-unminted \
            -- tests -p k2-mpc-base --test tier0_outside
          # per-node --base, two agents and the seed gap (tests/tier0_base.rs): each plant alone
          timed control_tier0_base control tier0-base -- tests -p k2-mpc-base --test tier0_base
          timed plant_t0b_base_whole_doc plant t0b-base-whole-doc \
            'k2-mpc-base::tier0_base/base_lands_untouched
             k2-mpc-base::tier0_base/base_refuses_moved
             k2-mpc-base::tier0_base/base_field_level
             k2-mpc-base::tier0_base/base_selector_at_v
             k2-mpc-base::tier0_base/base_created_keys_never_conflict
             k2-mpc-base::tier0_base/base_unproven_writer
             k2-mpc-base::tier0_base/weak_key_if_version
             k2-mpc-base::tier0_base/base_dry_run_refuses_alike
             k2-mpc-base::tier0_base/two_agents_one_drawing
             k2-mpc-base::tier0_base/swarm_on_one_doc
             k2-mpc-base::tier0_base/base_container_children_alone
             k2-mpc-base::tier0_base/base_container_own_change_refused' \
            crates/base/tests/tier0_base.rs '--base per node' MPC_T0V_MUTANT=base-whole-doc \
            -- tests -p k2-mpc-base --test tier0_base
          timed plant_t0b_base_ignored plant t0b-base-ignored \
            'k2-mpc-base::tier0_base/base_refuses_moved
             k2-mpc-base::tier0_base/base_selector_at_v
             k2-mpc-base::tier0_base/base_dry_run_refuses_alike
             k2-mpc-base::tier0_base/two_agents_one_drawing
             k2-mpc-base::tier0_base/swarm_on_one_doc
             k2-mpc-base::tier0_base/base_container_own_change_refused' \
            crates/base/tests/tier0_base.rs '--base per node' MPC_T0V_MUTANT=base-ignored \
            -- tests -p k2-mpc-base --test tier0_base
          timed plant_t0b_base_node_level_only plant t0b-base-node-level-only \
            'k2-mpc-base::tier0_base/base_field_level
             k2-mpc-base::tier0_base/base_refuses_moved
             k2-mpc-base::tier0_base/two_agents_one_drawing
             k2-mpc-base::tier0_base/swarm_on_one_doc
             k2-mpc-base::tier0_base/base_container_children_alone' \
            crates/base/tests/tier0_base.rs '--base per node' MPC_T0V_MUTANT=base-node-level-only \
            -- tests -p k2-mpc-base --test tier0_base
          timed plant_t0b_base_head_only plant t0b-base-head-only \
            'k2-mpc-base::tier0_base/base_selector_at_v
             k2-mpc-base::tier0_base/two_agents_one_drawing' \
            crates/base/tests/tier0_base.rs '--base per node' MPC_T0V_MUTANT=base-head-only \
            -- tests -p k2-mpc-base --test tier0_base
          timed plant_t0b_created_keys_conflict plant t0b-created-keys-conflict \
            'k2-mpc-base::tier0_base/base_created_keys_never_conflict
             k2-mpc-base::tier0_base/two_agents_one_drawing' \
            crates/base/tests/tier0_base.rs '--base per node' MPC_T0V_MUTANT=created-keys-conflict \
            -- tests -p k2-mpc-base --test tier0_base
          timed plant_t0b_pairing_assumed plant t0b-pairing-assumed \
            'k2-mpc-base::tier0_base/base_unproven_writer
             k2-mpc-base::tier0_base/base_dry_run_refuses_alike' \
            crates/base/tests/tier0_base.rs '--base per node' MPC_T0V_MUTANT=pairing-assumed \
            -- tests -p k2-mpc-base --test tier0_base
          timed plant_t0b_weak_key_guarded plant t0b-weak-key-guarded \
            'k2-mpc-base::tier0_base/weak_key_if_version
             k2-mpc-base::tier0_base/base_dry_run_refuses_alike' \
            crates/base/tests/tier0_base.rs '--base per node' MPC_T0V_MUTANT=weak-key-guarded \
            -- tests -p k2-mpc-base --test tier0_base
          timed plant_t0b_plan_on_stale_head plant t0b-plan-on-stale-head \
            'k2-mpc-base::tier0_base/base_refuses_moved
             k2-mpc-base::tier0_base/base_selector_at_v
             k2-mpc-base::tier0_base/base_dry_run_refuses_alike
             k2-mpc-base::tier0_base/two_agents_one_drawing
             k2-mpc-base::tier0_base/swarm_on_one_doc
             k2-mpc-base::tier0_base/base_container_own_change_refused' \
            crates/base/tests/tier0_base.rs '--base per node' MPC_T0V_MUTANT=plan-on-stale-head \
            -- tests -p k2-mpc-base --test tier0_base
          # a container's own record (index row format 3): the old count (every change to a
          # container its own) and the opposite fault (its own record not asked)
          timed plant_t0b_container_always_counted plant t0b-container-always-counted \
            'k2-mpc-base::tier0_base/base_container_children_alone' \
            crates/base/tests/tier0_base.rs '--base per node' MPC_T0V_MUTANT=container-always-counted \
            -- tests -p k2-mpc-base --test tier0_base
          timed plant_t0b_container_never_counted plant t0b-container-never-counted \
            'k2-mpc-base::tier0_base/base_container_own_change_refused' \
            crates/base/tests/tier0_base.rs '--base per node' MPC_T0V_MUTANT=container-never-counted \
            -- tests -p k2-mpc-base --test tier0_base
          timed plant_t0b_seed_gap_loses plant t0b-seed-gap-loses \
            'k2-mpc-base::tier0_base/seed_gap_race
             k2-mpc-base::tier0_base/wait_and_retry_hides_gap' \
            crates/base/tests/tier0_base.rs 'never a lost edit' MPC_T0V_MUTANT=seed-gap-loses \
            -- tests -p k2-mpc-base --test tier0_base
          timed plant_t0b_reach_ignored plant t0b-reach-ignored \
            'k2-mpc-base::tier0_base/hold_layer_covers_members
             k2-mpc-base::tier0_base/hold_block_covers_subtree
             k2-mpc-base::tier0_base/two_agents_one_drawing' \
            crates/base/tests/tier0_base.rs "a hold's reach" MPC_T0V_MUTANT=reach-ignored \
            -- tests -p k2-mpc-base --test tier0_base
          timed plant_t0b_reach_at_hold_time plant t0b-reach-at-hold-time \
            'k2-mpc-base::tier0_base/hold_layer_covers_members' \
            crates/base/tests/tier0_base.rs "a hold's reach" MPC_T0V_MUTANT=reach-at-hold-time \
            -- tests -p k2-mpc-base --test tier0_base
          timed plant_t0b_lease_held_whole_verb plant t0b-lease-held-whole-verb \
            'k2-mpc-base::tier0_base/swarm_on_one_doc
             k2-mpc-base::tier0_base/two_agents_one_drawing' \
            crates/base/tests/tier0_base.rs 'no refusal for overlap in time' MPC_T0V_MUTANT=lease-held-whole-verb \
            -- tests -p k2-mpc-base --test tier0_base
          # a hold binds an agent's whole-file write (tests/tier0_holds_write.rs): each plant alone
          timed control_tier0_holds_write control tier0-holds-write -- tests -p k2-mpc-base --test tier0_holds_write
          timed plant_t0h_whole_write_skips_holds plant t0h-whole-write-skips-holds \
            'k2-mpc-base::tier0_holds_write/whole_write_respects_holds
             k2-mpc-base::tier0_holds_write/whole_write_hold_reach' \
            crates/base/tests/tier0_holds_write.rs 'binds a whole-file write' MPC_T0V_MUTANT=whole-write-skips-holds \
            -- tests -p k2-mpc-base --test tier0_holds_write
          timed plant_t0h_hold_during_upload_missed plant t0h-hold-during-upload-missed \
            'k2-mpc-base::tier0_holds_write/whole_write_hold_during_upload' \
            crates/base/tests/tier0_holds_write.rs 'while the write uploads' MPC_T0V_MUTANT=hold-during-upload-missed \
            -- tests -p k2-mpc-base --test tier0_holds_write
          # a tier-0 batch (tests/tier0_batch.rs): each plant alone fails the rows that read what
          # it breaks, at their own assertions
          timed control_tier0_batch control tier0-batch -- tests -p k2-mpc-base --test tier0_batch
          timed plant_t0batch_commits_each plant t0batch-commits-each \
            'k2-mpc-base::tier0_batch/batch_one_version
             k2-mpc-base::tier0_batch/batch_all_or_nothing
             k2-mpc-base::tier0_batch/batch_strayed_union
             k2-mpc-base::tier0_batch/batch_base_per_node
             k2-mpc-base::tier0_batch/batch_claims_union
             k2-mpc-base::tier0_batch/batch_dry_run_matches_real
             k2-mpc-base::tier0_batch/batch_caps
             k2-mpc-base::tier0_batch/batch_seeds_index
             k2-mpc-base::tier0_batch/batch_race
             k2-mpc-base::tier0_batch/a_batch_commit_takes_the_group_durability' \
            crates/base/tests/tier0_batch.rs 'batch_' MPC_T0V_MUTANT=batch-commits-each \
            -- tests -p k2-mpc-base --test tier0_batch
          timed plant_t0batch_plans_on_head plant t0batch-plans-on-head \
            'k2-mpc-base::tier0_batch/batch_sees_staged
             k2-mpc-base::tier0_batch/batch_exact
             k2-mpc-base::tier0_batch/batch_base_per_node
             k2-mpc-base::tier0_batch/batch_dry_run_matches_real
             k2-mpc-base::tier0_batch/batch_race' \
            crates/base/tests/tier0_batch.rs 'batch_' MPC_T0V_MUTANT=batch-plans-on-head \
            -- tests -p k2-mpc-base --test tier0_batch
          timed plant_t0batch_compose_wrong plant t0batch-compose-wrong \
            'k2-mpc-base::tier0_batch/batch_sees_staged
             k2-mpc-base::tier0_batch/batch_exact
             k2-mpc-base::tier0_batch/batch_base_per_node
             k2-mpc-base::tier0_batch/batch_dry_run_matches_real
             k2-mpc-base::tier0_batch/batch_race' \
            crates/base/tests/tier0_batch.rs 'batch_' MPC_T0V_MUTANT=batch-compose-wrong \
            -- tests -p k2-mpc-base --test tier0_batch
          timed plant_t0batch_base_last_call_only plant t0batch-base-last-call-only \
            'k2-mpc-base::tier0_batch/batch_base_per_node' \
            crates/base/tests/tier0_batch.rs '--base is checked per node over every call' MPC_T0V_MUTANT=batch-base-last-call-only \
            -- tests -p k2-mpc-base --test tier0_batch
          timed plant_t0batch_claims_first_call plant t0batch-claims-first-call \
            'k2-mpc-base::tier0_batch/batch_claims_union' \
            crates/base/tests/tier0_batch.rs 'a hold any call reaches refuses' MPC_T0V_MUTANT=batch-claims-first-call \
            -- tests -p k2-mpc-base --test tier0_batch
          timed plant_t0batch_lease_whole_run plant t0batch-lease-whole-run \
            'k2-mpc-base::tier0_batch/batch_lease_rules
             k2-mpc-base::tier0_batch/batch_race' \
            crates/base/tests/tier0_batch.rs 'batch_' MPC_T0V_MUTANT=batch-lease-whole-run \
            -- tests -p k2-mpc-base --test tier0_batch
          timed plant_t0batch_stray_unchecked plant t0batch-stray-unchecked \
            'k2-mpc-base::tier0_batch/batch_strayed_union' \
            crates/base/tests/tier0_batch.rs 'a node no call declared refuses the batch' MPC_T0V_MUTANT=stray-unchecked \
            -- tests -p k2-mpc-base --test tier0_batch
          # own records under the kit's offset format (tests/blob_index_v2.rs, MPC_INDEX_MUTANT):
          # with the pack's own format used instead, the same format without own digests (an
          # older kit's) reads the row of format 3
          timed control_blob_index_v2 control blob-index-v2 -- tests -p k2-mpc-base --test blob_index_v2
          timed plant_own_offset_skipped plant own-offset-skipped \
            'k2-mpc-base::blob_index_v2/own_records_live_out_of_an_older_kits_reach' \
            crates/base/tests/blob_index_v2.rs "out of an older kit's reach" MPC_INDEX_MUTANT=own-offset-skipped \
            -- tests -p k2-mpc-base --test blob_index_v2
          # a tier-0 revert, undo and redo (tests/tier0_revert.rs): each plant alone fails the
          # rows that read what it breaks, at their own assertions
          timed control_tier0_revert control tier0-revert -- tests -p k2-mpc-base --test tier0_revert
          timed plant_t0rev_revert_takes_whole_version plant t0rev-revert-takes-whole-version \
            'k2-mpc-base::tier0_revert/revert_one_version
             k2-mpc-base::tier0_revert/undo_own_only
             k2-mpc-base::tier0_revert/revert_stray_refused
             k2-mpc-base::tier0_revert/revert_container_children_alone
             k2-mpc-base::tier0_revert/redo_head_on_a_guarded_merge | crates/base/tests/tier0_revert.rs | redo_head_on_a_guarded_merge' \
            crates/base/tests/tier0_revert.rs 'revert' MPC_T0V_MUTANT=revert-takes-whole-version \
            -- tests -p k2-mpc-base --test tier0_revert
          timed plant_t0rev_revert_overwrites plant t0rev-revert-overwrites \
            'k2-mpc-base::tier0_revert/revert_conflict_names_who
             k2-mpc-base::tier0_revert/revert_container_own_change_refused
             k2-mpc-base::tier0_revert/revert_overlap_still_refused_on_a_guarded_merge' \
            crates/base/tests/tier0_revert.rs 'since K refuses' MPC_T0V_MUTANT=revert-overwrites \
            -- tests -p k2-mpc-base --test tier0_revert
          timed plant_t0rev_container_always_counted plant t0rev-container-always-counted \
            'k2-mpc-base::tier0_revert/revert_container_children_alone' \
            crates/base/tests/tier0_revert.rs 'revert_container_children_alone' MPC_T0V_MUTANT=container-always-counted \
            -- tests -p k2-mpc-base --test tier0_revert
          timed plant_t0rev_container_never_counted plant t0rev-container-never-counted \
            'k2-mpc-base::tier0_revert/revert_container_own_change_refused' \
            crates/base/tests/tier0_revert.rs 'revert_container_own_change_refused' MPC_T0V_MUTANT=container-never-counted \
            -- tests -p k2-mpc-base --test tier0_revert
          timed plant_t0rev_revert_ignores_author plant t0rev-revert-ignores-author \
            'k2-mpc-base::tier0_revert/revert_needs_author_or_owner' \
            crates/base/tests/tier0_revert.rs 'revert_needs_author_or_owner' MPC_T0V_MUTANT=revert-ignores-author \
            -- tests -p k2-mpc-base --test tier0_revert
          timed plant_t0rev_undo_latest_any plant t0rev-undo-latest-any \
            'k2-mpc-base::tier0_revert/undo_own_only
             k2-mpc-base::tier0_revert/redo_head_on_a_guarded_merge | crates/base/tests/tier0_revert.rs | redo_head_on_a_guarded_merge' \
            crates/base/tests/tier0_revert.rs 'undo_own_only' MPC_T0V_MUTANT=undo-latest-any \
            -- tests -p k2-mpc-base --test tier0_revert
          timed plant_t0rev_redo_not_cleared plant t0rev-redo-not-cleared \
            'k2-mpc-base::tier0_revert/redo_cleared_by_new_edit' \
            crates/base/tests/tier0_revert.rs 'redo_cleared_by_new_edit' MPC_T0V_MUTANT=redo-not-cleared \
            -- tests -p k2-mpc-base --test tier0_revert
          timed plant_t0rev_revert_skips_claims plant t0rev-revert-skips-claims \
            'k2-mpc-base::tier0_revert/revert_held_refused' \
            crates/base/tests/tier0_revert.rs 'revert_held_refused' MPC_T0V_MUTANT=revert-skips-claims \
            -- tests -p k2-mpc-base --test tier0_revert
          timed plant_t0rev_revert_head_merges plant t0rev-revert-head-merges \
            'k2-mpc-base::tier0_revert/revert_head_on_a_guarded_merge
             k2-mpc-base::tier0_revert/undo_head_on_a_guarded_merge
             k2-mpc-base::tier0_revert/redo_head_on_a_guarded_merge' \
            crates/base/tests/tier0_revert.rs '_head_on_a_guarded_merge' MPC_T0V_MUTANT=revert-head-merges \
            -- tests -p k2-mpc-base --test tier0_revert
          # the mint floor and last_changed_by_caller (tests/tier0_floor.rs): each plant alone
          # fails the rows that read what it breaks, at their own assertions
          timed control_tier0_floor control tier0-floor -- tests -p k2-mpc-base --test tier0_floor
          timed plant_t0f_floor_ignored plant t0f-floor-ignored \
            'k2-mpc-base::tier0_floor/floor_kept_over_a_lower_save
             k2-mpc-base::tier0_floor/floor_never_lowered_by_history' \
            crates/base/tests/tier0_floor.rs 'never lower' MPC_T0V_MUTANT=floor-ignored \
            -- tests -p k2-mpc-base --test tier0_floor
          timed plant_t0f_floor_not_persisted plant t0f-floor-not-persisted \
            'k2-mpc-base::tier0_floor/floor_survives_a_reopen' \
            crates/base/tests/tier0_floor.rs 'row 2:' MPC_T0V_MUTANT=floor-not-persisted \
            -- tests -p k2-mpc-base --test tier0_floor
          timed plant_t0f_mine_counts_unsettled plant t0f-mine-counts-unsettled \
            'k2-mpc-base::tier0_floor/mine_unsettled_is_never_yours' \
            crates/base/tests/tier0_floor.rs 'row 6:' MPC_T0V_MUTANT=mine-counts-unsettled \
            -- tests -p k2-mpc-base --test tier0_floor
          # the opened-pin plants (differential::OpenedMutant, MPC_OPENED_MUTANT): each fails the
          # rows of tests/opened.rs that read what it breaks, at their own assertions
          timed control_opened control opened -- tests -p k2-mpc-base --test opened
          timed plant_opened_in_memory plant opened-in-memory \
            'k2-mpc-base::opened/opened_pin_persists
             k2-mpc-base::opened/pin_survives_rewrite
             k2-mpc-base::opened/live_opened_pin_persists' \
            crates/base/tests/opened.rs 'the pin outlives a restart' MPC_OPENED_MUTANT=opened-in-memory \
            -- tests -p k2-mpc-base --test opened
          timed plant_pin_unchecked plant pin-unchecked \
            'k2-mpc-base::opened/pin_checked_at_use' \
            crates/base/tests/opened.rs 'pin is dropped' MPC_OPENED_MUTANT=pin-unchecked \
            -- tests -p k2-mpc-base --test opened
          timed plant_pin_never_moves plant pin-never-moves \
            'k2-mpc-base::opened/pin_moves_with_outside_save
             k2-mpc-base::opened/live_pin_moves_with_outside_save' \
            crates/base/tests/opened.rs 'the pin follows the app' MPC_OPENED_MUTANT=pin-never-moves \
            -- tests -p k2-mpc-base --test opened
          timed plant_file_now_skips_check plant file-now-skips-check \
            'k2-mpc-base::opened/file_now_takes_in_first
             k2-mpc-base::opened/live_file_now_takes_in_first' \
            crates/base/tests/opened.rs 'not a stale one' MPC_OPENED_MUTANT=file-now-skips-check \
            -- tests -p k2-mpc-base --test opened
          timed plant_hold_ignored plant hold-ignored \
            'k2-mpc-base::opened/file_now_holds_write_backs
             k2-mpc-base::opened/live_file_now_holds_write_backs' \
            crates/base/tests/opened.rs 'held: the file waits' MPC_OPENED_MUTANT=hold-ignored \
            -- tests -p k2-mpc-base --test opened
          timed plant_opened_ignored plant opened-ignored \
            'k2-mpc-base::opened/opened_save_merges
             k2-mpc-base::opened/text_save_merges_from_opened
             k2-mpc-base::opened/text_clash_from_opened_reports_kept_pairs
             k2-mpc-base::opened/grid_save_merges_from_opened
             k2-mpc-base::opened/keyed_save_merges_from_opened' \
            crates/base/tests/opened.rs 'merged from the opened version' MPC_OPENED_MUTANT=opened-ignored \
            -- tests -p k2-mpc-base --test opened
          timed plant_base_is_always_known plant base-is-always-known \
            'k2-mpc-base::opened/no_pin_keeps_today' \
            crates/base/tests/opened.rs 'no pin keeps both' MPC_OPENED_MUTANT=base-is-always-known \
            -- tests -p k2-mpc-base --test opened
          timed plant_clash_merged plant clash-merged \
            'k2-mpc-base::opened/keyed_clash_keeps_both' \
            crates/base/tests/opened.rs 'a clash keeps both' MPC_OPENED_MUTANT=clash-merged \
            -- tests -p k2-mpc-base --test opened
          timed plant_view_check_skipped plant view-check-skipped \
            'k2-mpc-base::opened/keyed_merge_checks_pack_rules' \
            crates/base/tests/opened.rs 'the pack refused the merged doc' MPC_OPENED_MUTANT=view-check-skipped \
            -- tests -p k2-mpc-base --test opened
          timed plant_stamp_ignored plant stamp-ignored \
            'k2-mpc-base::opened/stamped_base_first
             k2-mpc-base::opened/unknown_stamp_keeps_both' \
            crates/base/tests/opened.rs 'stamp decides' MPC_OPENED_MUTANT=stamp-ignored \
            -- tests -p k2-mpc-base --test opened
          timed plant_text_base_synced plant text-base-synced \
            'k2-mpc-base::opened/text_save_merges_from_opened
             k2-mpc-base::opened/text_clash_from_opened_reports_kept_pairs' \
            crates/base/tests/opened.rs 'merged from the opened version' MPC_OPENED_MUTANT=text-base-synced \
            -- tests -p k2-mpc-base --test opened
          timed plant_kept_pairs_dropped plant kept-pairs-dropped \
            'k2-mpc-base::opened/text_clash_from_opened_reports_kept_pairs' \
            crates/base/tests/opened.rs 'kept pairs: the live line' MPC_OPENED_MUTANT=kept-pairs-dropped \
            -- tests -p k2-mpc-base --test opened
          # the host's count of the native engine's load-check bugs (NativeLoadChecks::p0, the plant
          # MPC_ADAPTER_PLANT): leaving out the write-back disagreements fails its sum row at the sum
          timed control_p0 control p0-count -- tests -p k2-mpc-base --features native --lib engine::native::tests::p0_counts_both_kinds_of_engine_bug
          timed plant_p0_ignores_disagreements plant p0-ignores-disagreements \
            'k2-mpc-base/engine::native::tests::p0_counts_both_kinds_of_engine_bug' \
            crates/base/src/engine/native.rs 'row: the P0 count sums both kinds' MPC_ADAPTER_PLANT=p0-ignores-disagreements \
            -- tests -p k2-mpc-base --features native --lib engine::native::tests::p0_counts_both_kinds_of_engine_bug
          # the lent record reads (MPC_ADAPTER_PLANT, the kit's lib with the native engine): each of
          # the adapter's record sources copying what it holds in memory, as a source that doesn't
          # lend does, fails its own row of store/native_lent_tests.rs at its lent assert
          timed control_lent_reads control lent-reads -- tests -p k2-mpc-base --features native --lib store::native_lent_tests
          timed plant_read_cow_default_on_records plant read-cow-default-on-records \
            'k2-mpc-base/store::native_lent_tests::in_memory_records_lend_every_record' \
            crates/base/src/store/native_lent_tests.rs 'is lent in place' MPC_ADAPTER_PLANT=read-cow-default-on-records \
            -- tests -p k2-mpc-base --features native --lib store::native_lent_tests
          timed plant_read_cow_default_on_stored_records plant read-cow-default-on-stored-records \
            'k2-mpc-base/store::native_lent_tests::stored_records_lend_their_pending_tail_and_rewrites' \
            crates/base/src/store/native_lent_tests.rs 'is lent in place' MPC_ADAPTER_PLANT=read-cow-default-on-stored-records \
            -- tests -p k2-mpc-base --features native --lib store::native_lent_tests
          timed plant_read_cow_default_on_pinned plant read-cow-default-on-pinned \
            'k2-mpc-base/store::native_lent_tests::a_loads_records_lend_what_the_doc_holds_in_memory' \
            crates/base/src/store/native_lent_tests.rs 'is lent in place' MPC_ADAPTER_PLANT=read-cow-default-on-pinned \
            -- tests -p k2-mpc-base --features native --lib store::native_lent_tests
          timed plant_read_cow_default_on_backing plant read-cow-default-on-backing \
            'k2-mpc-base/store::native_lent_tests::a_docs_records_lend_what_their_variant_lends' \
            crates/base/src/store/native_lent_tests.rs 'is lent as its variant lends it' MPC_ADAPTER_PLANT=read-cow-default-on-backing \
            -- tests -p k2-mpc-base --features native --lib store::native_lent_tests
          # the native engine's single-writer mode (MPC_ADAPTER_PLANT, the kit's lib with the native
          # engine): each fault fails its own row of store/native_mode_tests.rs (or the blame copy's
          # row) at that row's assert, the row alone selected
          timed control_mode_rows control mode-rows -- tests -p k2-mpc-base --features native --lib store::native_mode_tests
          timed plant_commit_s_record_dropped plant commit-s-record-dropped \
            'k2-mpc-base/store::native_mode_tests::every_commit_writes_its_s_record_with_it' \
            crates/base/src/store/native_mode_tests.rs 'the commit wrote the change and its S record' MPC_ADAPTER_PLANT=commit-s-record-dropped \
            -- tests -p k2-mpc-base --features native --lib store::native_mode_tests::every_commit_writes_its_s_record_with_it
          timed plant_purge_s_before_marker plant purge-s-before-marker \
            'k2-mpc-base/store::native_mode_tests::a_purge_keeps_its_s_record_after_its_markers' \
            crates/base/src/store/native_mode_tests.rs 'one S record for the purge' MPC_ADAPTER_PLANT=purge-s-before-marker \
            -- tests -p k2-mpc-base --features native --lib store::native_mode_tests::a_purge_keeps_its_s_record_after_its_markers
          timed plant_cut_sets_stable plant cut-sets-stable \
            'k2-mpc-base/store::native_mode_tests::a_cut_of_a_single_writer_doc_takes_no_s_step' \
            crates/base/src/store/native_mode_tests.rs 'the cut of a single-writer doc' MPC_ADAPTER_PLANT=cut-sets-stable \
            -- tests -p k2-mpc-base --features native --lib store::native_mode_tests::a_cut_of_a_single_writer_doc_takes_no_s_step
          timed plant_open_stable_not_written plant open-stable-not-written \
            'k2-mpc-base/store::native_mode_tests::an_open_that_lifts_s_writes_it_before_returning' \
            crates/base/src/store/native_mode_tests.rs 'the store holds the lifted S record' MPC_ADAPTER_PLANT=open-stable-not-written \
            -- tests -p k2-mpc-base --features native --lib store::native_mode_tests::an_open_that_lifts_s_writes_it_before_returning
          # the lift's generation check skipped: the open is still refused (the doc's own check of
          # what a commit wrote), so the row catches it where the lift's check is the only guard,
          # the store holding the lift's record too (the same property: nothing written on a
          # moved store)
          timed plant_lift_ignores_moved_gen plant lift-ignores-moved-gen \
            'k2-mpc-base/store::native_mode_tests::an_open_whose_store_moved_writes_nothing' \
            crates/base/src/store/native_mode_tests.rs 'only the other write is stored' MPC_ADAPTER_PLANT=lift-ignores-moved-gen \
            -- tests -p k2-mpc-base --features native --lib store::native_mode_tests::an_open_whose_store_moved_writes_nothing
          # the same lift fault met by a reload's next edit (store/native_purge_tests.rs): the torn
          # arm's edit after the reload is refused MPCE-E580, caught at that assert, the row alone
          timed plant_open_stable_not_written_reload plant open-stable-not-written-reload \
            'k2-mpc-base/store::native_purge_tests::a_reloaded_doc_edits_purges_and_reloads_with_no_e580' \
            crates/base/src/store/native_purge_tests.rs 'no MPCE-E580' MPC_ADAPTER_PLANT=open-stable-not-written \
            -- tests -p k2-mpc-base --features native --lib store::native_purge_tests::a_reloaded_doc_edits_purges_and_reloads_with_no_e580
          timed plant_copy_as_twin plant copy-as-twin \
            'k2-mpc-base/session::native_beta_tests::the_blame_checks_copy_is_independent_of_the_live_doc' \
            crates/base/src/session/native_beta_tests.rs 'the copy found' MPC_ADAPTER_PLANT=copy-as-twin \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::the_blame_checks_copy_is_independent_of_the_live_doc
          # the native engine's store switches (MPC_ADAPTER_PLANT, the kit's lib with the native
          # engine): a purge's or a cut's switch never released, or released before the store's
          # commit, fails its own rows of store/native_switch_tests.rs at their own asserts (each
          # row runs under the plants that reach it), and the session's purge row
          timed control_switch_rows control switch-rows -- tests -p k2-mpc-base --features native --lib store::native_switch_tests
          timed plant_purge_switch_never_released plant purge-switch-never-released \
            'k2-mpc-base/store::native_switch_tests::an_edit_between_a_purge_and_its_commit_is_refused_then_taken | crates/base/src/store/native_switch_tests.rs | commit is taken
             k2-mpc-base/store::native_switch_tests::a_purges_switch_is_released_after_its_commit | crates/base/src/store/native_switch_tests.rs | released once, after the store
             k2-mpc-base/store::native_switch_tests::a_purge_of_a_doc_no_store_holds_takes_the_next_edit | crates/base/src/store/native_switch_tests.rs | a doc no store holds is taken' \
            crates/base/src/store/native_switch_tests.rs 'row:' MPC_ADAPTER_PLANT=purge-switch-never-released \
            -- tests -p k2-mpc-base --features native --lib store::native_switch_tests
          timed plant_purge_switch_released_at_stage plant purge-switch-released-at-stage \
            'k2-mpc-base/store::native_switch_tests::an_edit_between_a_purge_and_its_commit_is_refused_then_taken | crates/base/src/store/native_switch_tests.rs | commit is refused MPCE-E584
             k2-mpc-base/store::native_switch_tests::a_purges_switch_is_released_after_its_commit | crates/base/src/store/native_switch_tests.rs | released once, after the store' \
            crates/base/src/store/native_switch_tests.rs 'row:' MPC_ADAPTER_PLANT=purge-switch-released-at-stage \
            -- tests -p k2-mpc-base --features native --lib store::native_switch_tests
          timed plant_cut_switch_never_released plant cut-switch-never-released \
            'k2-mpc-base/store::native_switch_tests::a_new_doc_takes_edits_after_its_first_cut
             k2-mpc-base/store::native_switch_tests::a_stored_doc_takes_edits_after_each_kind_of_cut' \
            crates/base/src/store/native_switch_tests.rs 'cut is taken' MPC_ADAPTER_PLANT=cut-switch-never-released \
            -- tests -p k2-mpc-base --features native --lib store::native_switch_tests
          timed plant_cut_switch_released_before_commit plant cut-switch-released-before-commit \
            'k2-mpc-base/store::native_switch_tests::a_cuts_switch_is_released_after_the_stores_commit' \
            crates/base/src/store/native_switch_tests.rs 'switch released after the store' MPC_ADAPTER_PLANT=cut-switch-released-before-commit \
            -- tests -p k2-mpc-base --features native --lib store::native_switch_tests
          timed control_switch_session control switch-session -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::the_next_edit_after_a_native_purge_is_taken
          timed plant_purge_switch_never_released_session plant purge-switch-never-released-session \
            'k2-mpc-base/session::native_beta_tests::the_next_edit_after_a_native_purge_is_taken' \
            crates/base/src/session/native_beta_tests.rs 'the next edit after the purge is taken' MPC_ADAPTER_PLANT=purge-switch-never-released \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::the_next_edit_after_a_native_purge_is_taken
          # list and map roots on a native store (MPC_ADAPTER_PLANT, the kit's lib with the native
          # engine): the kit's cut writing record 1 of a checkpoint that takes several records
          # without its parts fails the root-kinds row at its reload after the cut, the only row
          # of the native store's rows (every store::native module) to fail
          timed control_native_store_rows control native-store-rows -- tests -p k2-mpc-base --features native --lib store::native
          timed plant_cut_drops_checkpoint_parts plant cut-drops-checkpoint-parts \
            'k2-mpc-base/store::native_root_kind_tests::list_and_map_roots_read_back_after_the_kits_cut' \
            crates/base/src/store/native_root_kind_tests.rs 'row: the cut store reloads' MPC_ADAPTER_PLANT=cut-drops-checkpoint-parts \
            -- tests -p k2-mpc-base --features native --lib store::native
          # the adapter's list and map roots (store::native_structured_tests, through the
          # test-only structured constructor): the no-op entries, the order of a mixed change's
          # edits, the holder contract and the check of a change's entries
          timed plant_no_op_entries_dropped plant no-op-entries-dropped \
            'k2-mpc-base/store::native_structured_tests::list_and_map_edits_and_reads_match_yrs' \
            crates/base/src/store/native_structured_tests.rs 'row: the applied entries' MPC_ADAPTER_PLANT=no-op-entries-dropped \
            -- tests -p k2-mpc-base --features native --lib store::native
          timed plant_structured_before_text plant structured-before-text \
            'k2-mpc-base/store::native_structured_tests::a_change_mixing_text_and_list_edits_reads_as_on_yrs' \
            crates/base/src/store/native_structured_tests.rs 'row: the mixed change applies' MPC_ADAPTER_PLANT=structured-before-text \
            -- tests -p k2-mpc-base --features native --lib store::native
          timed plant_winner_unmasked plant winner-unmasked \
            'k2-mpc-base/store::native_structured_tests::list_and_map_edits_and_reads_match_yrs k2-mpc-base/store::native_structured_tests::winner_keeps_the_kits_contract' \
            crates/base/src/store/native_structured_tests.rs 'row: winner' MPC_ADAPTER_PLANT=winner-unmasked \
            -- tests -p k2-mpc-base --features native --lib store::native
          timed plant_check_runs_skips_structured plant check-runs-skips-structured \
            'k2-mpc-base/store::native_structured_tests::a_wrong_list_entry_fails_the_adapters_check' \
            crates/base/src/store/native_structured_tests.rs 'catches a wrong list entry' MPC_ADAPTER_PLANT=check-runs-skips-structured \
            -- tests -p k2-mpc-base --features native --lib store::native
          # hunk parity (MPC_ADAPTER_PLANT, the kit's lib with the native engine): the kit's hunk
          # check skipped on the native path lets an empty insertion the kit refuses reach the
          # engine, which takes it: the shape row and the random row of
          # engine/hunk_parity_tests.rs each fail at their 'the engines end alike' assert
          timed control_hunk_parity control hunk-parity -- tests -p k2-mpc-base --features native --lib engine::hunk_parity_tests
          timed plant_hunk_check_skipped plant hunk-check-skipped \
            'k2-mpc-base/engine::hunk_parity_tests::each_hunk_shape_ends_alike_on_both_engines
             k2-mpc-base/engine::hunk_parity_tests::random_hunk_lists_end_alike_on_both_engines' \
            crates/base/src/engine/hunk_parity_tests.rs 'the engines end alike' MPC_ADAPTER_PLANT=hunk-check-skipped \
            -- tests -p k2-mpc-base --features native --lib engine::hunk_parity_tests
          # switching a doc's engine, the re-mint (MPC_BETA_PLANT, the kit's lib): run lengths
          # taken as bytes put the target's IDs where its engine didn't, refused by the re-mint's
          # own ID check, at the Unicode row's re-mint (ASCII rows have bytes = units); one client
          # for all the text, or no provenance rows rebuilt, fail every row's attribution (each
          # row has several authors and restored text); the carry leaving a run out is refused by
          # its decode check as text; two runs' owners swapped in the rebuilt clients rows, or a
          # stand-in root's span naming the wrong change, keep every ID well formed (the ID check
          # passes) and fail the rows at their attribution asserts
          timed control_remint control remint -- tests -p k2-mpc-base --lib session::live::remint_tests
          timed plant_switch_units_as_bytes plant switch-units-as-bytes \
            'k2-mpc-base/session::live::remint_tests::remint_round_trip_unicode' \
            crates/base/src/session/live/remint_tests.rs 'the re-mint failed' MPC_BETA_PLANT=switch-units-as-bytes \
            -- tests -p k2-mpc-base --lib session::live::remint_tests
          timed plant_switch_blames_import plant switch-blames-import \
            'k2-mpc-base/session::live::remint_tests::remint_round_trip_plain
             k2-mpc-base/session::live::remint_tests::remint_round_trip_unicode
             k2-mpc-base/session::live::remint_tests::remint_round_trip_large
             k2-mpc-base/session::live::remint_tests::remint_carry_turns_the_restored_copy_into_the_current_text' \
            crates/base/src/session/live/remint_tests.rs 'attribution' MPC_BETA_PLANT=switch-blames-import \
            -- tests -p k2-mpc-base --lib session::live::remint_tests
          timed plant_switch_drops_provenance plant switch-drops-provenance \
            'k2-mpc-base/session::live::remint_tests::remint_round_trip_plain
             k2-mpc-base/session::live::remint_tests::remint_round_trip_unicode
             k2-mpc-base/session::live::remint_tests::remint_round_trip_large
             k2-mpc-base/session::live::remint_tests::remint_carry_turns_the_restored_copy_into_the_current_text' \
            crates/base/src/session/live/remint_tests.rs 'attribution' MPC_BETA_PLANT=switch-drops-provenance \
            -- tests -p k2-mpc-base --lib session::live::remint_tests
          timed plant_revert_carry_drops_run plant revert-carry-drops-run \
            'k2-mpc-base/session::live::remint_tests::remint_carry_turns_the_restored_copy_into_the_current_text' \
            crates/base/src/session/live/remint_tests.rs "the carry's decode check passes" MPC_BETA_PLANT=revert-carry-drops-run \
            -- tests -p k2-mpc-base --lib session::live::remint_tests
          timed plant_switch_swaps_run_authors plant switch-swaps-run-authors \
            'k2-mpc-base/session::live::remint_tests::remint_round_trip_plain
             k2-mpc-base/session::live::remint_tests::remint_round_trip_unicode
             k2-mpc-base/session::live::remint_tests::remint_round_trip_large
             k2-mpc-base/session::live::remint_tests::remint_carry_turns_the_restored_copy_into_the_current_text' \
            crates/base/src/session/live/remint_tests.rs 'attribution' MPC_BETA_PLANT=switch-swaps-run-authors \
            -- tests -p k2-mpc-base --lib session::live::remint_tests
          timed plant_switch_stand_in_wrong_change plant switch-stand-in-wrong-change \
            'k2-mpc-base/session::live::remint_tests::remint_round_trip_plain
             k2-mpc-base/session::live::remint_tests::remint_round_trip_unicode
             k2-mpc-base/session::live::remint_tests::remint_round_trip_large
             k2-mpc-base/session::live::remint_tests::remint_carry_turns_the_restored_copy_into_the_current_text' \
            crates/base/src/session/live/remint_tests.rs 'attribution' MPC_BETA_PLANT=switch-stand-in-wrong-change \
            -- tests -p k2-mpc-base --lib session::live::remint_tests
          # the same plants with the native engine: each row goes standard -> native -> standard
          # and native -> standard -> native, and the carry runs to both engines
          timed control_remint_native control remint-native -- tests -p k2-mpc-base --features native --lib session::live::remint_tests
          timed plant_switch_units_as_bytes_native plant switch-units-as-bytes \
            'k2-mpc-base/session::live::remint_tests::remint_round_trip_unicode' \
            crates/base/src/session/live/remint_tests.rs 'the re-mint failed' MPC_BETA_PLANT=switch-units-as-bytes \
            -- tests -p k2-mpc-base --features native --lib session::live::remint_tests
          timed plant_switch_blames_import_native plant switch-blames-import \
            'k2-mpc-base/session::live::remint_tests::remint_round_trip_plain
             k2-mpc-base/session::live::remint_tests::remint_round_trip_unicode
             k2-mpc-base/session::live::remint_tests::remint_round_trip_large
             k2-mpc-base/session::live::remint_tests::remint_carry_turns_the_restored_copy_into_the_current_text' \
            crates/base/src/session/live/remint_tests.rs 'attribution' MPC_BETA_PLANT=switch-blames-import \
            -- tests -p k2-mpc-base --features native --lib session::live::remint_tests
          timed plant_switch_drops_provenance_native plant switch-drops-provenance \
            'k2-mpc-base/session::live::remint_tests::remint_round_trip_plain
             k2-mpc-base/session::live::remint_tests::remint_round_trip_unicode
             k2-mpc-base/session::live::remint_tests::remint_round_trip_large
             k2-mpc-base/session::live::remint_tests::remint_carry_turns_the_restored_copy_into_the_current_text' \
            crates/base/src/session/live/remint_tests.rs 'attribution' MPC_BETA_PLANT=switch-drops-provenance \
            -- tests -p k2-mpc-base --features native --lib session::live::remint_tests
          timed plant_revert_carry_drops_run_native plant revert-carry-drops-run \
            'k2-mpc-base/session::live::remint_tests::remint_carry_turns_the_restored_copy_into_the_current_text' \
            crates/base/src/session/live/remint_tests.rs "the carry's decode check passes" MPC_BETA_PLANT=revert-carry-drops-run \
            -- tests -p k2-mpc-base --features native --lib session::live::remint_tests
          timed plant_switch_swaps_run_authors_native plant switch-swaps-run-authors \
            'k2-mpc-base/session::live::remint_tests::remint_round_trip_plain
             k2-mpc-base/session::live::remint_tests::remint_round_trip_unicode
             k2-mpc-base/session::live::remint_tests::remint_round_trip_large
             k2-mpc-base/session::live::remint_tests::remint_carry_turns_the_restored_copy_into_the_current_text' \
            crates/base/src/session/live/remint_tests.rs 'attribution' MPC_BETA_PLANT=switch-swaps-run-authors \
            -- tests -p k2-mpc-base --features native --lib session::live::remint_tests
          timed plant_switch_stand_in_wrong_change_native plant switch-stand-in-wrong-change \
            'k2-mpc-base/session::live::remint_tests::remint_round_trip_plain
             k2-mpc-base/session::live::remint_tests::remint_round_trip_unicode
             k2-mpc-base/session::live::remint_tests::remint_round_trip_large
             k2-mpc-base/session::live::remint_tests::remint_carry_turns_the_restored_copy_into_the_current_text' \
            crates/base/src/session/live/remint_tests.rs 'attribution' MPC_BETA_PLANT=switch-stand-in-wrong-change \
            -- tests -p k2-mpc-base --features native --lib session::live::remint_tests
          # the targets check's model (MPC_TOOLS_PLANT, the tools binary's unit tests, src/
          # targets.rs): a test or bench target a command names (--test NAME, --bench NAME)
          # counted as only built when its `test` flag is off (the old rule) fails the two
          # named rows at their asserts; the unnamed `cargo test` row reads built either way.
          # The tools binary is its own workspace: --no-fail-fast (its own nextest settings)
          timed control_tools_targets control tools-targets -- tests --manifest-path tools/mpc-tools/Cargo.toml --lib targets::tests --no-fail-fast
          timed plant_named_test_false_as_build plant named-test-false-as-build \
            'mpc-tools/targets::tests::a_test_false_target_named_by_test_is_run
             mpc-tools/targets::tests::a_bench_false_target_named_by_bench_is_run' \
            src/targets.rs "is run" MPC_TOOLS_PLANT=named-test-false-as-build \
            -- tests --manifest-path tools/mpc-tools/Cargo.toml --lib targets::tests --no-fail-fast
          plants_summary ;;
  # scripts/check.sh's fmt and clippy, on a node (--needs rust@stable+clippy+rustfmt on k2-node
  # 0.46.7, else tools/job.sh's job-local toolchain); a --repo job only (the whole workspace)
  # first: the tree is the commit (tools/lint-guard.sh; its plants in tools/test-lint-guard.sh),
  # so every lint step below checks the committed files, never ones an earlier step changed
  lint) timed lint_guard_selftest sh tools/test-lint-guard.sh
          timed lint_guard sh tools/lint-guard.sh .
          timed fmt lint cargo fmt -p k2-mpc-base -p k2-mpc-spec-undo -- --check
          timed clippy lint cargo clippy -p k2-mpc-base -p k2-mpc-spec-undo --all-targets -- -D warnings
          # the kit alone with every target and no feature a workspace member turns on (the
          # conformance crate's turn on the native engine above): a host builds the kit without
          # it, so test-only code a native row alone uses shows as dead code here
          timed clippy_base_alone lint cargo clippy -p k2-mpc-base --all-targets -- -D warnings
          timed clippy_mutants lint cargo clippy -p k2-mpc-spec-undo --all-targets --features mutants -- -D warnings
          # the kit's lib alone, as a host builds it: no test cfg and no feature a workspace member
          # turns on, so a value read only by a test-build counter shows as dead code here
          timed clippy_lib lint cargo clippy -p k2-mpc-base --lib -- -D warnings
          # the tools binary (tools/mpc-tools): its own workspace and lock
          timed tools_fmt lint cargo fmt --manifest-path tools/mpc-tools/Cargo.toml -- --check
          timed tools_clippy lint cargo clippy --locked --manifest-path tools/mpc-tools/Cargo.toml --all-targets -- -D warnings
          # and still the commit after every step (none may format or edit what it checks)
          timed lint_guard_after sh tools/lint-guard.sh .
          ;;
  # --show-output: each pin test prints how many rows it checked (a pass that checked none fails)
  tools) timed tools_build cargo test --locked --manifest-path tools/mpc-tools/Cargo.toml --no-run
          timed tools cargo test --locked --manifest-path tools/mpc-tools/Cargo.toml -- --show-output
          # every RustSec advisory for a crate in any tracked lock fails unless the repo's ignore
          # list (tools/advisories-ignore.txt) names it (tools/check-advisories.sh), and its
          # self-test (a lock at an advised version, an ignore entry matching nothing: each red
          # alone); cargo-deny installed once into the job's cache (the lane cache in a job)
          CD=${K2_JOB_CACHE:-$HOME/.cargo}/cargo-deny; PATH="$CD/bin:$PATH"; export PATH
          timed cargo_deny sh -c 'cargo deny --version > /dev/null 2>&1 || cargo install -q --locked --root "$1" cargo-deny' sh "$CD"
          timed advisories sh tools/check-advisories.sh
          timed advisories_selftest sh tools/test-check-advisories.sh
          ;;
  *) echo "unknown PART $PART" >&2; exit 2 ;;
esac
