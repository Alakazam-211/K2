# List and map roots on the native engine (design)

**Status:** ruled, and built behind `MPC-E162`. `MPC-E162` stays on for every doc a host opens;
everything here is reached through the adapter's test-only structured constructors
(`NativeDoc::new_stored_structured_for_tests`, `NativeDoc::from_store_structured_for_tests`),
which skip `native_roots`, and a `Doc` on such a doc (`Doc::on_engine_for_tests`). `MPC-E162`
lifts for real opens only after the native engine documents its list and map surface, by a
later ruling (§9).

**Goal.** `NativeDoc` meets the kit's `EngineDoc` contract for movable-list and map roots the
way the Yrs adapter does, so `Doc`, the session's keyed paths (views, watch, the element index,
the audit, keyed undo) and packs need no engine branch. Where the two engines differ, the
adapter keeps the kit's contract and the difference is written down here, with a row.

**The store and cut transport** (row
`store::native_root_kind_tests::list_and_map_roots_read_back_after_the_kits_cut`, plant
`cut-drops-checkpoint-parts`): a doc with a text, a movable-list and a map root, edited straight
on the engine's doc, is committed, cut by the kit (its checkpoint taking record 1 and its
parts), reloaded, and read back after the cut (each change by its position, the text root at
each version, each change before the cut refused as compacted history), all equal to what the
host held. That row stays; the rows of §8 add the kit's own edits and reads on top.

---

## 0. One module, one version

The native engine keeps its list and map surface (their edits, the entries a change reports
for them, the reads of their state and holders) out of its documentation: internal, and free
to change within its 0.0.x releases (it lists such changes under Breaking as a courtesy, not a
promise). Its refusal codes are under its stable-code promise.

- **One module.** Every use the kit makes of that surface is in `engine/native/structured.rs`;
  no other kit file names it. The guard row
  `store::native_structured_tests::only_the_adapters_one_module_names_the_engines_list_and_map_surface`
  reads every Rust file of the kit (build output and vendored crates aside) and fails if a file
  other than that module names the engine's list and map module, its reads of them, its list
  and map edits or applied entries (by the adapter's names for them or their paths), or its
  list and map root kinds; it also checks that the module names them (not vacuous). A Breaking
  change to that surface costs one file.
- **One version.** The kit keeps its exact pin of the native engine (`=0.0.5` today); the
  module's doc names the version it was written against.
- **Refusals by code.** The module maps the engine's op refusals by their codes, never their
  text (§4).

## 1. Schema: kit kinds to engine kinds

`native_schema(schema, rule)` and `native_kind` (`engine/native.rs`; the list and map kinds
from `structured::root_kind`) under the root rule each doc keeps:

| Kit kind | Engine root kind | `RootRule::TextOnly` (every real open) | `RootRule::Structured` (test builds) |
|---|---|---|---|
| `Text` | text | yes | yes |
| `MovableList` | movable list | `MPC-E162` | yes |
| `Map` | map | `MPC-E162` | yes |
| `RichText`, `List`, `Tree` | none | `Unsupported` (from `check_schema`, before any engine) | `Unsupported` |

`native_kind` answers `Unsupported(kind)` for the last row (the kit's code for a kind no engine
implements), not `MPC-E162`, so `MPC-E162` keeps one meaning: "this kind works on Yrs but isn't
switched to the native engine yet".

## 2. Edits: kit ops to engine ops

The two models line up one to one:

| Kit (`elem.rs`) | Native engine | Notes |
|---|---|---|
| `Anchor::{Start, End, After(k), Before(k)}` | `Start, End, After(k), Before(k)` | the same lowering rules |
| `ListOp::Insert { key, at, value }` | `Insert` | |
| `ListOp::Move { key, to }` | `Move` | |
| `ListOp::Delete { key }` | `Delete` | of a deleted element: a no-op (§4) |
| `ListOp::Restore { key }` | `Restore` | of a live element: a no-op (§4) |
| `ListOp::Set { key, value }` | `Set` | |
| `ListOp::Drop { key }` | `Drop` | of a live element: refused |
| `MapOp::Set { key, value }` | `Set` | |
| `MapOp::Delete { key }` | `Delete` | of an absent key: a no-op (§4) |
| (none) | the covering restore, the nested-map ops | never sent by the kit |
| `Key`, map keys, `Value::{Null, Str}` | the same rules and variants | infallible conversions |

**Element and write addressing.** The kit names elements by `Key` only; the engine lowers keys
to its element IDs, so nothing in the kit maps element IDs. On the native engine every write is
its own event, so a write's `WriteId` is `{ client: agent, change: seq, op: 0 }` (ruled), O(1)
both ways: the applied entries' writes and `winner`'s answers map the same way. An op that
writes nothing takes no seq; its entry's `WriteId` is `{ client, change: the agent's next seq
before the change, op: 1, 2, ... }` in the change's op order, which no write of the engine has
(a change that writes nothing shares that number with the client's next change, as on Yrs).
`WriteId`'s doc says so.

**`WriteId::same_change`** (ruled): it meant "two ops of one change" on Yrs and would mean "one
write" on the native engine, and no product path calls it, so it is test-only now
(`#[cfg(test)]`, `pub(crate)`), its doc saying it is the Yrs engine's. The rows that call it,
each unchanged (each runs on the Yrs engine):

| Row | Use | Under this design |
|---|---|---|
| `elem.rs`, `tests::` the `WriteId` encode/decode row (two asserts at its end) | `same_change` true for two ops of one change, false across clients | unchanged, test-only |
| `engine/structured_tests.rs::write_ids_are_unique_even_for_changes_that_only_remove` | no two changes share it; two ops of one change do | unchanged, Yrs |
| `engine/structured_tests.rs`, helper `slots_of` (the move-rule rows' slots of one change) | the slots a change made | unchanged, Yrs |

No ignored row calls it; no pack and no host calls it (an untruncated search of the kit, every
pack and the host's own code; the packs' and the host's matches are test names only).

**Order of a change's edits.** The engine gives a change's IDs in edit order: each text scalar
(deletes included) takes a seq, and each list or map op that writes takes one. So the adapter
sends a change's text edits first and its list and map edits after them, each class in the
caller's order (lists and maps never share a root with text, so the reorder changes no result).
Text IDs then stay exactly what `IdOrder::Native` predicts (`Made::firsts`, the session's text
undo), and the rule matches the Yrs adapter's. The applied report goes back in the caller's
edit order (§4). A change with a list or map edit always asks the engine for its entries (with
its hunks), whatever the doc's hunks setting: the kit's report of its ops needs them.

## 3. Reads

| `EngineDoc` read | Native engine read | Adapter rule |
|---|---|---|
| `list` | list | as is |
| `elem` | elem | `Live(i)`, hidden → `Deleted`, dropped → `Unknown` (as on Yrs, which forgets it) |
| `elem_value` | elem value | as is (dropped and unknown: `None`) |
| `hidden` | hidden (not dropped) | into a `BTreeMap` |
| `places` | places (dropped not listed) | as is |
| `left_chain(root, key, max)` | left chain (at most 8) | empty for a key with no place (unknown or dropped); truncated to `max`; for `max` over 8, the kit's rule from `places` |
| `map` | map (plain values) | into a `BTreeMap` |
| `map_get` | map get | as is |
| `winner(root, key, facet)` | winner | event → `WriteId` (§2), with the kit's contract kept below |

`winner` keeps the kit's contract where the engine knows more:
- an unknown or dropped element: `None` on every facet;
- list `Existence` of a live element: `None` (the engine always has a holder, the insert or the
  restore; Yrs keeps none, and the audit and keyed undo compare holders across a change);
- list `Value` never set since an insert that gave no value: `None` (the engine's holder is the
  insert; Yrs writes no value register for it);
- map `Value` of an absent key: `None` (the engine's holder is the delete);
- map facets other than `Value`: `None`.

Row `winner_keeps_the_kits_contract` holds these on both engines; the parity row compares every
register's holder after every change (§8).

## 4. Applied reports and IDs

The kit's `Applied::List` / `Applied::Map` hold one entry per op, in op order (`elem.rs`). The
engine's entries hold every field the kit needs, with one difference: **an op that writes
nothing is left out** (a delete of a deleted element, a restore of a live one, a map delete of
an absent key). Yrs reports such an op as `Effect::None { winner }`. The adapter rebuilds the
kit's per-op report:

1. Walk the change's list and map ops beside the engine's entries: an op whose root, key and
   kind match the next entry takes it; any other op wrote nothing. (Exact: an op that wrote
   nothing leaves the state as it was, so the next op on its key that matches its kind is the
   one after a write that changed it.) An op that can't be a no-op and has no entry, or an entry
   left over, is a malformed change.
2. A no-op's entry, as the Yrs adapter gives it: its value at that point and, for a restore of a
   live element, its live index at that point (both read from the entries around it on its key,
   carried across the root's other entries, or from the reads after the change);
   `Effect::None { winner }` with the existence holder at that point for a delete of a deleted
   element, none for a restore of a live element or a map delete of an absent key.
3. `Effect::Visible` / `Hidden` map as they are. A move of a live element to where it already
   is, or a set of the value it already holds, the engine writes (its own write holds the
   register) but reports as `None { winner }` with that write as the winner; the kit, as on
   Yrs, reports every move and set as written, so such an entry maps to `Visible`. (On a
   deleted element and on a map key, the engine already reports such writes as written.) Any
   other engine entry with `None { winner }` maps its holder as §3 does. A drop's value after
   is none (nothing shows), as on Yrs.
4. Entries go back in the caller's edit order, one `Applied` per edit.

`Edited::update` is the change's update (`None` when every op wrote nothing, as on Yrs).
`Made::firsts` stays empty for every list and map edit. The order check after a change becomes:
the change's seqs run from the agent's next seq through the text seqs `IdOrder::Native`
predicts, then one per list or map write the engine reported, each once (the adapter's order
refusal, as today, when not).

**Refusals, by code.** The engine refuses a list or map op with its root, the op's index **in
its edit** (pinned: `the_engines_op_index_counts_within_its_edit`) and a code. The adapter
maps the code to the kit's `DocError::Op { root, index, refusal }`:

| Engine refusal | Kit `OpRefusal` | Row |
|---|---|---|
| unknown key | `UnknownKey` (the target, or the anchor when the target is known before the op) | `each_op_refusal_code_maps_to_its_kit_refusal` |
| key reused | `KeyExists` | the same |
| self anchor | `SelfAnchor` | the same |
| drop of a live element | `NotDeleted` | the same |
| bad key (a map key) | `BadMapKey` (the kit's own key check says why) | the same, and the index row |
| target dropped | `UnknownKey` (the kit reads a dropped element as unknown) | `ops_on_a_dropped_element_are_refused_as_target_dropped` (every op kind, from the engine) |
| anchor dropped | `UnknownKey` (the anchor) | `anchors_on_a_dropped_element_are_refused_as_anchor_dropped` (every anchored op, from the engine) |
| anchor removed concurrently (a rebased move) | `AnchorRemovedConcurrently` (new) | the mapping row, beside anchor dropped |
| key reused concurrently (a rebased insert) | `KeyReusedConcurrently` (new) | the mapping row |
| any other | `DocError::Engine` with the engine's code, as today | the mapping row |

The two concurrent refusals are the other writer's doing, never the author's mistake, so they
are their own kit refusals, not `UnknownKey` / `KeyExists`; each has its own problem word in
the error report (`anchor_removed_concurrently`, `key_reused_concurrently`). `OpRefusal` gains
both and becomes `#[non_exhaustive]` (a public API change, in the CHANGELOG). A single-writer
doc never meets them (they come from an op rebased onto another writer's change).

The engine names the root and the op's index, not the edit: the edit is the first of the
change's list and map edits on that root with an op at that index. The kit's own paths edit a
root once per change, so that is exact for them; a caller that edits one root in two edits of
one change may see the key named from the wrong one.

## 5. The check of a change

The adapter's debug check (`check_runs`) compares a change's text runs with `firsts`; its
structured half (debug builds, `structured::check_entries`) checks that each list op's last
entry on its key holds what the reads after the change give (live index and value) and each map
op's last entry its value; the writes' seqs are the order check of §4. Plant
`check-runs-skips-structured` turns the half off; row
`a_wrong_list_entry_fails_the_adapters_check` makes one entry wrong (a test hook) and catches
the check failing.

## 6. Undo

Text undo (`session/undo.rs`) doesn't touch list or map roots. Keyed undo, redo and revert
(`session/live/grid_undo.rs`) do, through `Doc` only: they judge each op against the keyed state
and the element index's holder, then make an ordinary change with the inverse ops. So keyed undo
needs nothing engine-specific beyond §2 to §4, provided `winner` keeps the kit's contract (§3)
and the index's writes are mapped as §2 says.

It uses neither the native engine's own provenance stamps (the kit keeps its own rows and
passes none, as for text) nor its covering restore: keyed undo restores with the plain
`Restore` (ruled). Moving it to the covering restore would let an undo succeed beside another
person's later delete, which changes what a person sees: a product decision, not this build
(§9).

## 7. What stays refused

- **Tree, rich text, plain list roots:** `Unsupported` on every engine (`check_schema`), and
  `native_kind` answers the same (§1).
- **Real opens with a list or map root on the native engine:** `MPC-E162`, unchanged, at
  `Doc::new_on`, `Doc::load_on`, the native create and load from records, and the engine switch.
- **Nested maps:** the kit has none; the adapter never sends the engine's nested-map ops and
  `map` lists plain values only.
- **The engine switch of a doc with a list or map root:** declined as today (`not_text`); the
  element index, row marks and overwrite notes stay `NeverOnText` until a switch of keyed docs
  is designed.

## 8. Rows

In `store/native_structured_tests.rs`, each through the test-only structured constructor, each
plant caught by its own rows alone (`tools/tests/full.sh`, the plants part):

1. **Parity of edits and reads** (`list_and_map_edits_and_reads_match_yrs`): one script of list
   and map changes (every op, every no-op, one between two writes of its key in one change,
   moves to every anchor, deletes and restores across changes, a drop, an insert with no value
   and a set of no value) on a Yrs doc and a native doc; after each change the applied entries
   (writes named by their place in the script), the reads of §3 for every key the script names
   and every register's holder are equal. Plants `no-op-entries-dropped`, `winner-unmasked`.
2. **A mixed change** (`a_change_mixing_text_and_list_edits_reads_as_on_yrs`): list, text, map,
   text, in that order: the text takes the first seqs (the predicted firsts and the text roots'
   IDs agree), the list and map writes the seqs after them, and the change reads as on Yrs (the
   texts, the list, the map, the applied entries in the caller's order). Plant
   `structured-before-text`.
3. **The winner contract** (`winner_keeps_the_kits_contract`): §3's cases on both engines.
   Plant `winner-unmasked`.
4. **The check** (`a_wrong_list_entry_fails_the_adapters_check`, debug builds). Plant
   `check-runs-skips-structured`.
5. **Refusals:** the index in its edit (`the_engines_op_index_counts_within_its_edit`, from the
   engine and through the kit on both engines), target dropped and anchor dropped (each from the
   engine, every op kind, and through the kit on both engines), and every code's mapping
   (`each_op_refusal_code_maps_to_its_kit_refusal`).
6. **Writes that change nothing** (`a_write_that_changes_nothing_reads_as_written_on_both_engines`):
   a move to the same place and a set of the same value, on a live element, a deleted one and a
   map key: the engine's report pinned (the two on the live element show nothing, its own write
   holding), and both engines through the kit report each as written, its write holding the
   register (§4, item 3).
7. **The one module** (`only_the_adapters_one_module_names_the_engines_list_and_map_surface`).

Not built yet: keyed undo, redo and revert on a native doc (they run in a live session, whose
native paths are text-only: §9), and the history after the kit's cut through the kit's own
edits (the transport row's shape with `Doc` edits).

### Rows asserting `MPC-E162` or `Unsupported` today (an untruncated search), old → new

| Row | Asserts | Under this design |
|---|---|---|
| `engine/native/replica_tests.rs:85-130` | `Doc::new_on` / `Doc::load_on` of list and map schemas on the native engine refuse `MPC-E162` with `root` and `kind`; Yrs opens them | unchanged (`MPC-E162` stays on) |
| `session/live/engine_switch_tests.rs:976-1029` | switching a text + map pack to the native engine refuses `MPC-E162`, nothing written | unchanged |
| `session/live/engine_switch_tests.rs:1182-1225` | the same on a fresh store, no keys asked | unchanged |
| `errors/tests.rs:142-146` | `RootKindNotNative` and `Unsupported(Tree)` are in the all-variants list | unchanged |
| `errors/tests.rs:763-769` | `MPC-E162` exits as its standard twin `Unsupported(Tree)` | unchanged |
| `engine/structured_tests.rs:658` | a plain list root is `Unsupported(List)` (Yrs) | unchanged |
| goldens: `tests/golden/errors/registry.snapshot:57`, `explain/MPC-E162.txt`, `capabilities.json:1936`, `capabilities-file.json:954` | the entry and its words | unchanged; the words change only when `MPC-E162` lifts for list and map (§9) |

The adapter's old `Unsupported(MovableList)` / `Unsupported(Map)` answers are gone; no row
asserted them (a text-only doc never reaches them, since its schema has no such root).

## 9. Not in this design

- **`MPC-E162` lifts for real opens only after the native engine documents its list and map
  surface**, by a later ruling. Until then the surface stays behind the one module of §0.
- When it lifts, at least: the session's native paths that assume text only (the native synced
  state and its carrier, the text replica, the state size), the engine switch of keyed docs,
  keyed undo on a native live session (its rows), and the `MPC-E162` words in the registry, the
  explain page and the error docs.
- **Keyed undo through the covering restore** (§6): a product decision, since it changes what a
  person sees.
