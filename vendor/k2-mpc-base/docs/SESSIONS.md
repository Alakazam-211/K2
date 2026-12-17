# Sessions

The contract a host codes against: `k2_mpc_base::session`. A session is one loaded doc
plus the people and agents in it. The host owns identity, permission, time, transport and
files; the kit owns the doc, its history, presence and merge rules.

This document covers the **command-line path**: participants send text edits and the kit makes every
engine update itself. Nothing here decodes bytes from a client (`untrusted-wire` stays off).

## Pieces

| Type | Who provides it | What it is |
|---|---|---|
| `Host` | host | `rights(who, key)`, `now_ms()`, `on_event(&AuditEvent)`; tier 0: `conflict_dir(file)` (default: beside the file), `conflict_copy_name(file_name, at_ms, who)` (default `None`: the pack's name) |
| `Pack` | each file type | `schema()`, `decode(bytes)`, `encode(content, codec)`, `normalize_input(root, text)`, `verbs()` (its own edit verbs, default none), `writes_bom(root, codec)` (default: from `encode`; [Writing a BOM file](#writing-a-bom-file)), `check_merged(root, text)` (default: every text passes; see "A merge the pack refuses" under Outside edits), `checks_edits()` and `check_edit(view, edits)` (default: not asked; see [A pack's check of every live change](#a-packs-check-of-every-live-change)) |
| `TextFilePack` | kit | a plain-text pack in one line: `TextFilePack::new("markdown", 4 << 20)` (root `source`) |
| `SessionManager` | kit | one per store: `open`, `open_file`, `get`, `loaded_keys`, `rekey`, `tick`, `poll_disk`, `expire_idle`, `unload_idle`, `recheck_rights`, `delete_doc`, `delete_space`, `stats`, `release`; tier 0: `with_blob_store`, `open_blob`, `open_blob_file`, `get_blob`, `promote_blob_file`, `promote_blob` ([Tier 0 → text](#tier-0--text-v092)), `demote_text_file`, `demote_text` ([Text → tier 0](#text--tier-0)) |
| `Session` | kit | one per loaded doc (`Arc<Session>`, `Send + Sync`) |
| `ConnId` | kit | one connection (a tab, a `watch`, a CLI caller); `Copy`, passed to every call |
| `Config` | host | every limit below; `Config::default()` then set fields |
| `tools` | kit | the text verbs (`cat`, `grep`, `sed`, `patch`...) and `Session::run_tool` ([Tools](#tools)) |
| `parity` | kit | `PersonAction` (one per parity row, each for text, blob or both: `Tier`), the verb `Registry` (`for_pack`, `for_tier`), the harnesses `parity::check` and `check_blob` ([Parity](#parity)) |
| history | kit | `Session::undo_with`, `redo_with`, `revert`, `restore`, `name_version`, `versions`, `log`, `diff_version`, `show` ([Undo and redo](#undo-and-redo), [Versions and history](#versions-and-history), [Revert](#revert)) |
| agent presence | kit | `Session::claim`, `renew_claim`, `release_claim`, `claims`, `claim_remaining_ms`, `register_waiter`, `cancel_waiter`, `activity`; `ClaimPolicy` on edits; `Notes` on `run_tool` ([Agent presence](#agent-presence-amendment-13)) |

A host's audit event (`Host::on_event`) is emitted after its change commits: a crash right after a commit can lose the event; the store's history is the record.

**Host rules.** `Host` methods are called **with a session locked**. They must be quick and
must not call back into the kit, or they deadlock. Events carry metadata only, never doc content.

**Order under load.** A doc's session lock and the store's one writer (shared by every doc in
the store) are taken by whoever comes first while nobody waiting is due, so a writer back to back
keeps going cheaply. A waiting call passed over by 128 later agent calls is handed the lock next,
and a person's call or the manager's tick is handed it ahead of agents as soon as it waits: with
the edit rate limit lifted and agents writing back to back, on the person's doc or on others in
the same store, a person's edit waits behind at most the agent edit in progress. While a person
waits for a doc's lock, the agent holding it writes to the store ahead of other agents. A person's (or
the tick's) calls made back to back each go ahead of a waiting agent, so they can stretch an
agent's wait past 128 calls by as many; the per-participant edit rate limit bounds that.

## Lifecycle

1. `SessionManager::new(Arc<DocStore>, Arc<dyn Host>, Config)`.
2. `open(pack, &key, initial_bytes)`:
   - returns the loaded session if there is one;
   - otherwise loads the doc from the store;
   - otherwise imports `initial_bytes`. The pack decodes them, and the doc, the import update
     (by the reserved participant `kit:import`, via `disk`) and an `Import` version are stored
     in **one transaction**.

   Errors:
   - `Declined { code, message }`: the pack refused the file (`too_large`, `not_utf8`,
     `binary`, `mixed_line_endings`). Nothing is stored.
   - `NotFound`: no stored doc and no bytes.
   - `PackMismatch`: the stored doc belongs to another pack.
   - `EngineMismatch { stored, stored_format, engine, engine_format }` (v0.10.1): the stored
     doc's engine stamp names another engine, or another stored-state format, than this
     build runs. Nothing of it is read and nothing changes (`MPC-E520`, exit 6). See
     [The engine stamp](#the-engine-stamp-v099).
   - `NativeEngineMissing { stored, stored_format }`: the stored doc is on the native engine,
     and this build doesn't include it. That doc alone is refused, nothing of it read or
     changed; the store and its other docs work (`MPC-E169`, exit 6). It is its own variant,
     never `Store(_)`, on every session call that meets such a doc (open, delete).
   - `NativeBetaOff`: a create on the native engine with the Beta off (`MPC-E167`, exit 2;
     [The native engine (a Beta)](#the-native-engine-a-beta)).

   `open_file(pack, &key, path, root)` is the same for a doc that lives in a file, which
   the session then keeps in sync ([Disk sync](#disk-sync)). `open` stays for docs without a
   file (tests, in-memory use). `open_with` and `open_file_with` take `OpenOptions`: the
   engine a doc they make runs on (`DocEngine`, the standard engine by default).
3. Join to get a **connection**. Each call returns `Joined { conn: ConnId, client, version,
   replaced }` (`replaced` is `None` except from `join_replacing`).
   - `join(participant, Stay)` always opens a new connection. Use it for anything with its own
     lifetime: a tab's socket (`Stay::Held`), `watch` or `open` (`Stay::Held`).
   - `join_shared(participant, Stay)` reuses the pid's existing shared connection with the same
     `via`, or opens one. Use it for one-shot verbs (`Stay::UntilIdle`), so an agent running many
     verbs keeps one connection and one client ID. Every client ID stays in the doc's state
     for good.
   - `join_replacing(participant, Stay, prev: ClientId)` (v0.10.1) is `join` for a reconnect:
     it also closes the connection of this doc holding client ID `prev`, when that one is the
     same pid's, as `leave` closes it (claims end, caret gone, subscriptions closed), under
     the same lock, so nothing reaches the old connection between; the pid stays present
     (no participant `Left`). `replaced` names the closed connection. A `prev` no present
     connection holds, or another pid's, is ignored silently: that connection is untouched
     and the call is a plain `join` (`replaced: None`).
   - `join_with(participant, Stay, &JoinOptions)` (v0.10.1) is either, with options:
     `JoinOptions::label("another tab")` labels the connection on the roster (its `Device`;
     host text, never doc text: control characters dropped, trimmed, at most
     `DEVICE_LABEL_MAX` = 64 characters, never a refusal), and `.shared(true)` is
     `join_shared`'s reuse (a label given relabels the reused connection).
     `.replacing(prev)` is `join_replacing`'s close of `prev`, with a label: a replacing join's
     label is the one given at that join, never the replaced connection's, so a host
     reconnecting a tab passes its label again (`join_with(.., &JoinOptions::new()
     .label(l).replacing(prev))`).
4. Every per-participant call takes the `ConnId`. It is `Copy`, doesn't borrow the session,
   and is unique in the process. A connection that left, expired or was kicked, or that
   belongs to another session or to before an unload, gets `NotJoined { conn }`: join again.
5. Leaving:
   - `leave(conn)` closes one connection. The pid stays present while it has others.
   - `kick(pid)` closes all of the pid's connections.
   - If the host stops granting read, all of the pid's connections close.
   - Idle expiry: `expire_idle()` closes connections without a hold after `idle_leave_ms`
     (60 s) with no call. `touch(conn)` keeps a connection present.
6. Unloading. A session can be unloaded when it has **no connections and no handle outside the
   pool**. It unloads after `idle_unload_ms` (10 min, `unload_idle()`), or least recently used
   first while the pool is over `memory_budget_bytes` (checked on every `open`). Unloading
   loses nothing, and it compacts a log of `unload_compact_entries` or more first.
7. `release()` is for process hand-off. Every file is written back, every session closes,
   and later calls on them fail with `Released`. The kit drops its store handles. Once the host drops its own, the redb file
   is free for the next process (`DocStore::open_with_retry`).

   **One opener per store.** The store library takes an exclusive OS lock on the store file
   when a `DocStore` opens it and holds it for the store's life; the OS drops it when the
   process exits, however it ends, and no lock file is left behind. A second opener, in this
   process or another, is refused `StoreError::Locked` (`MPC-E505` `store_locked`, exit 6:
   "Another process has this document open"), before anything is read or written.
   `DocStore::open_with_retry(path, wait)` waits for the holder instead, and is refused the
   same way past its deadline. Each try is the open itself: the store it finds free it keeps,
   so another opener can't take it between the try and the open.

   **The store's cache.** The store library keeps the pages it reads and writes in memory up
   to a size, as the process's own heap (not a mapping of the file), and frees them only by
   evicting at that size. A store holds every doc of its host, so this is one cache per
   process, shared by all docs, filled only as pages are read, and not counted in
   `memory_budget_bytes`. The kit sets it on purpose:
   `StoreSettings::DEFAULT` (64 MiB), or the host's choice through
   `StoreSettings::new(cache_bytes)`, from 16 MiB to 1 GiB (outside it,
   `StoreSettingsError::CacheOutOfRange`), given at `DocStore::open_with(path, settings)` or
   `DocStore::open_with_retry_with(path, wait, settings)`; `open` and `open_with_retry` use the
   default. A rewrite (a purge's) opens its fresh file with the store's own settings.
   `DocStore::settings()` says what the store runs with; the manager's `Config::store` is set
   from it, and `capabilities` lists it as `store_cache_bytes`. Below 16 MiB the edit path
   slows; above 64 MiB a cache helps only when it holds every page the host reads and the
   system has dropped the file from its own page cache (a host with very many docs and a cold
   system cache may want more).
8. Deleting: `delete_doc(&key)` / `delete_space(space)` close the loaded sessions of those
   docs, then erase them from the store ([Deleting docs](#deleting-docs)).

The host drives time: call `tick()` on a timer (about once a second). It closes idle
connections, cuts idle versions, runs version retention and the revert window (every
`history_tick_ms`), runs the disk stat backup and due write-backs, and unloads idle sessions,
all on `Host::now_ms`, and returns a `TickReport { left, written, ingested, unloaded, errors,
versions_cut, versions_thinned, reverts_dropped, native_cuts, .. }`. With native documents it
also runs the cut queue ([The native engine (a Beta)](#the-native-engine-a-beta)).
(`expire_idle()` and `unload_idle()` remain for hosts without files.) The kit starts no
threads of its own. `recheck_rights()` per session, or `SessionManager::recheck_rights()` over
every loaded doc, is the host's periodic rights re-check.
`SessionManager::loaded_keys()` lists the loaded docs (text and tier 0), sorted by space then
path; it never loads anything.

### The engine stamp (v0.10.1)

Every stored doc records the engine and the stored-state format that wrote it
(`DocMeta::engine` / `engine_format`: `yrs-0.28` / 2 today; a blob doc's is `none` / 0).
Since v0.10.1 a text session checks it on every load from the store: `open`, `open_file`,
the reopen after a promotion, and the reload after a failed store write (if that reload
is refused, the session closes with `Broken`). The pack is checked first, so a blob doc
opened by a text pack is still `PackMismatch`.

- **The same engine** is the same family (the name up to its first `-`: `yrs`) **and** the
  same format. The rest of the name is the library version that wrote the doc, for the
  record: a library update that keeps the format reads its docs as they are.
- **An unstamped doc** (an empty `engine`, whatever its format) loads as this engine's.
  Every store the kit wrote stamps its docs (the stamp has been in the doc record since
  the first store format), so only a host's own `DocStore::create` or `put_meta` can leave
  it empty. Loading doesn't restamp it.
- **Tier 0** reads no engine state (blob versions are bytes), so no stamp applies; a blob
  doc is known by its pack, `kit:blob`.
- `Doc::from_store` and `DocStore::load` are below the check: a host that rebuilds a doc
  from the store itself checks `DocMeta` first. `DocStore::load` refuses another engine's doc
  whole itself (`ForeignEngine`, `MPC-E520`), before decoding any of its log, and refuses a
  log whose entries aren't all of its doc's engine (`Corrupt("log entry engine")`).
- **A native doc in a build without the native engine** is refused on its own: opening,
  deleting or loading it gives `NativeEngineMissing` (`MPC-E169`, exit 6; the store's
  `StoreError::NativeEngineMissing`, a session's `SessionError::NativeEngineMissing`), its rows
  never read or changed. The store opens, and its other docs open, edit and save as usual. A
  build with the native engine deletes a native doc like any doc it owns, its engine store
  with it.

### Native documents: keys

A document on the native engine (feature `native`; a Beta, below) needs two
keys, `NativeKeys`: its equivocation-digest key and its store secret. In the engine's words,
and in `MPCE-E566`'s, "the store" is one document's records, so both keys are **per
document**. A session gets them from the host per document (`NativeKeysFor::keys`, given to the
manager with `SessionManager::with_native_keys`; asked when a native document is made or
loaded). It asks by the document's `NativeDocId`: the store's salt (16 random bytes the store
mints once, at its first ask, and keeps in two `meta` rows, which kits without the native engine
copy through and never read) and the document's id in that store (reserved before a create, so
the keys exist before its first records). Both stay the same for the document's life, a rename
included, and no two documents share them, in one store or in two. The `DocKey` comes too, for
the host's own records; a rename changes it, so keys are never derived from it. The host's
duties:

- **Make both** unpredictable and distinct, one pair per document, neither computable from the
  other without the host's secret: from its CSPRNG, or derived from `NativeDocId::bytes()` under
  a master secret of its own (for example HKDF-SHA256 with a distinct label for each key). The
  kit makes neither.
- **Keep them together, outside the store:** never in the kit's store file, and pass both on
  every open of that document.
- **Never reuse them** for another document, and never make new ones for a document that has
  native records.
- **Losing them loses the document:** its records can't be opened without both, and nothing in
  the kit recovers them.
- **Rotation isn't supported.**

A native document the host has no keys for (`keys` gives `None`, or the manager has no
`NativeKeysFor`) is refused with [`MPCE-E566`](ERRORS.md#engine-ids)
`store_secret_missing`, and nothing is written.
Its next step says the same: "The host supplies the store's secret and keeps it outside the
store; pass it on every open. Never make a new secret for a store that has native records."
`NativeKeys`'s `Debug` prints neither value, and nothing serialises it.

### The native engine (a Beta)

With feature `native`, a host may make a text document on the native engine instead of the
standard one (Yrs). It is a Beta: off by default, text file types only.

- **The engine is chosen when the document is made, and only then.**
  `SessionManager::open_with` / `open_file_with` take `OpenOptions { engine }`
  (`DocEngine::Standard`, the default, or `DocEngine::Native`). Opening a stored document loads
  it on the engine its stamp names, whatever the options say.
- **The switch:** `Config::native_beta` (default `false`). With it off, a create on the native
  engine is refused before anything is read or made, `MPC-E167` `native_beta_off` (exit 2,
  `SessionError::NativeBetaOff`). Documents already on the native engine open, edit and save
  whatever it says.
- **One replica, several participants.** A native document has one replica: the host's
  server-side document. People (the live hunk channel, `edit_at_base`), agents (the verbs, `write
  --base`) and readers (change events, a snapshot and `events_since`) all join it through the
  session's calls, each participant its own writer, with presence, claims, undo per participant
  and attribution as on Yrs. Nothing in a session takes or gives sync bytes; the `Doc`'s own sync
  calls refuse a native document's sync bytes (`MPC-E166` `native_one_replica`) and Yjs bytes
  (`MPC-E168` `native_no_yjs`), exit 2, nothing applied.
- **Every change is durable with its engine records:** the change's log row names the engine's
  change by position, and its records are written in the same transaction (an import's with the
  document it makes).
- **The disk replica is text only:** the file's texts at the sync point, stored in the synced
  state in a kit-neutral form (never engine bytes). An outside save is merged from those texts,
  as on Yrs; a write-back stores the document's texts, with no engine encode.
- **The live-text cap:** a native document's live text, its text roots together, stays within
  the native engine's limit on the text one change may carry (4 MiB at its default limits, which
  the kit never changes). An edit that would grow it past is refused with the cap's own code,
  `SessionError::NativeTextCap` (`MPC-E909` `native_text_cap`, exit 2, as the standard engine's
  size limits): nothing applied, nothing dropped. An edit that shrinks
  it always applies. An outside save that would grow it past is declined (`too_large`); the
  document stays as it was.
- **Purge** runs as on Yrs: the owner's purge, whatever its scope, purges the kit's tables, and
  the native engine erases every deleted element of the document's text everywhere its records
  hold it (on Yrs the document keeps no deleted content); the live text stays. The engine's
  purge is one change, logged as a change of no text by the owner, written with the rewrites of
  the records that held erased content and the kit's purge in one store transaction. Another live
  instance of the document refuses it (`MPC-E523`), nothing written.
- **No move to or from tier 0:** demoting a native document, or promoting at its key, is refused
  (`SessionError::NativeNoTier0`, `MPC-E721` `native_no_tier0`, exit 4, as the standard engine's
  refusals of those calls), nothing changed.
- **The cut cadence is a host setting,** `Config::native_cut_cadence` (a `CutCadence`, listed by
  `capabilities` as `native_cut_floor`, `native_cut_ceiling`, `native_cut_divisor`,
  `native_cut_bytes_from_changes` and `native_cut_bytes_divisor`). `CutCadence::due` is the
  whole rule; with `n` the document's changes in total and `T(n) = min(ceiling, max(floor, n /
  divisor))`:
  - up to `bytes_from_changes` changes in total, a cut is due once the changes since the last
    cut reach `T(n)`;
  - above it, once they reach `T(n)` **and** the bytes of the records written since the last
    cut reach the checkpoint's bytes divided by `bytes_divisor`; never before `T(n)` changes;
  - forced (`CutDue::Forced`: cut while editing goes on) at twice the rule that governs:
    `2·T(n)` changes, and above `bytes_from_changes` twice the byte threshold too;
  - a large uncut document (`CutDue::LargeUncut`: its cut waits for idle) past twice the
    ceiling in changes; above `bytes_from_changes`, past twice the forced threshold in both
    figures (more than `4·T(n)` changes and a tail of more than four times the byte
    threshold), so a document under continuous edits is forced before it is ever left for idle.

  The kit counts both byte figures itself, from the records it writes: the checkpoint's bytes
  are those of the records the document's last cut wrote, the tail's those written since. The
  default, `CutCadence::BETA`, is `min(200, max(100, n / 30))` changes and, above 30,000
  changes, a tail of a fortieth of the checkpoint's bytes. `CutCadence::new` refuses a floor of
  0, a floor over the ceiling, a ceiling past 10,000, a divisor of 0, a byte rule from 0 changes
  and a byte divisor of 0 (`CadenceError`). A document takes the setting at its next open.
- **The cut queue's settings are host settings,** `Config::native_cut_queue` (a
  `CutQueueSettings`, listed by `capabilities` as `native_cut_idle_ms`, `native_cut_duty_pct`
  and `native_cut_slow_ms`). A cut is background work that competes with editing, so the
  manager queues the native documents that are due and runs their cuts one at a time:
  - one entry per document, ordered forced first (a document at twice its cadence, or past its
    size budget), then the most changes since its last cut, then the oldest; the cadence says
    whether a document is due and why, the queue when;
  - a cut that isn't forced runs only when no native commit came for `native_cut_idle_ms`
    (default 250 ms); a forced one runs while editing goes on;
  - cuts take at most `native_cut_duty_pct` of the time (default 10%): after a cut that took
    `d` ms, none starts for `d * (100 / duty - 1)` ms (1.8 s after a 200 ms cut), forced ones
    included;
  - a refused cut stays queued and is tried again after that gap;
  - a cut over `native_cut_slow_ms` (default 250 ms) is reported slow (report only).

  `CutQueueSettings::new` refuses an idle window of 0 or past a minute, a duty outside 1% to
  50% and a slow threshold of 0 (`CutQueueError`). **The queue is per `SessionManager`, so a
  host runs one manager per process** (as it does already, one per store): only then is one
  cut at a time a rule for the whole host.
- **How a native document is cut.** After each commit of a native document's records (a change,
  an outside save, a purge) its session asks whether a cut is due (`CutCadence::due`; a cheap
  question that cuts nothing) and, if it is, queues the document with the manager. No cut runs
  on an edit's path. `tick()` runs the queue after everything else and before the idle unloads:
  at most one cut per tick, under that document's session lock, its wall time measured. Right
  after a cut the kit asks the allocator to return the memory it freed to the OS. A clean
  unload (an idle unload, or one to keep the memory budget) and a host's close (`close`,
  `close_where`) cut a document with changes since its last cut on its way out, counted
  against the duty, and ask again once the session is out of the pool. The kit's own call is
  glibc's `malloc_trim(0)` (elsewhere nothing yet); a host built with another allocator passes
  that allocator's call as `Config::release` (`HostRelease::new(f)`, `f` a plain
  `fn() -> MemoryRelease` that usually returns `MemoryRelease::ByHost { returned }`), and the
  kit calls it instead, at every point; the kit never links an allocator itself.
  `capabilities` lists `host_release` (0 or 1).
  Since v0.24 a tick that wrote a doc back releases too, at most once per
  `Config::release_after_write_ms` (default 30 s; 0 never), unless its cut already did:
  `TickReport::memory_released_after_write`. A Yrs doc makes no cut; without it, what its
  write-backs and outside saves freed stays with the allocator.
  The tick reports it all: `TickReport::native_cuts` (`NativeCut { key, ms, tail, why, outcome,
  slow, released }`, `why` one of `NativeCutWhy::{Cadence, Unload, Forced}`, `outcome` one of
  `NativeCutOutcome::{Done, Refused}`, `released` what the release after a made cut did),
  `native_cuts_deferred` (documents due and waiting: not idle yet, inside the duty gap, or
  behind the one cut a tick runs) and `memory_released` (`MemoryRelease`, after the queued
  cut). A slow cut is also `AuditEvent::NativeCutSlow { key, ms, tail }`; a cut
  that fails is in `TickReport::errors`, the document back on the generation its store holds.
  These are a native document's cuts, not the history's versions (`versions_cut`).
- **Exit codes:** every native refusal exits as the standard engine's refusal in the same
  situation (or, with none, in the class it was ruled into); a row holds the table.
- **A native document's log rows.** A native document's state is its engine's records; of its
  log rows a session reads only the newest one's position (its version) and the recent authors.
  So an open reads only its newest 1,024 log rows, and each cut trims the log to them, in the
  cut's own transaction (the newest row always stays, so the next change's position is never
  one a row had). Its change rows (its history and blame), provenance and revert records are
  kept as on Yrs. An open checks the rows it reads (an older row was checked when it was
  written, and a purge checks every row).
- **Not yet:** conversion between the engines isn't there.

## Identity, connections and attribution

- `Participant { pid, name, colour, kind, via, home, on_behalf_of }` is **stamped by the host**
  from its own authentication: `Participant::new(pid, name, colour, kind, via)`, then
  `.home(..)` / `.on_behalf_of(..)`. `pid` is the host's stable id. It must not be empty or
  start with `kit:` (the kit's own: `kit:import`, `kit:external`).
- **One pid, many connections.** A person may have two tabs, or run a CLI call while a
  `watch` runs. Each connection gets its own fresh, random 53-bit client ID. It is never 0
  or 1, and never one this doc has used before (the store's client table is checked).
  - The client ID is recorded durably as the pid's with its first change, in the change's own
    transaction, so a join that never writes leaves no row. An agent or an own replica with
    edit rights has its owner and kind rows from its join; one that joined read-only has them
    from the first call that sees its edit rights, so an agent whose every join is read-only
    still reuses one ID once it can edit.
  - Two tabs never share a client ID, which a Yjs doc requires.
- Every change is logged with `author = pid`, the connection's client ID, `at_ms`, `via` and
  `on_behalf_of`. Blame reads the client ID→pid mapping, so all of a pid's connections
  attribute to that pid.

### Person-writer reuse (v0.14.0)

On by default (`Config::reuse_person_writers`); it takes effect only for a join with a device
key, so a host that sends none sees nothing of it. Every client ID stays in the doc's state for
good, so a fresh one per connection grows a long-lived doc with every tab and reconnect. A
person's (or App guest's) join with a **device key** (`JoinOptions::device(key)`) takes one of
that person's writers on that device instead:

- **Never two live holders.** A writer held by a present connection is never handed out; a
  second tab of the device takes another free one, or a fresh one.
- **A writer is free** after `Session::release(conn)` (the client's `bye`: it holds nothing
  unsent and is done with the writer), or after any end of a `JoinOptions::device_stateless`
  connection (a command-line verb). **Any other end parks it** (a dropped socket, idle, a kick,
  lost rights, a host close, an unload, a crash): only the client's own reclaim takes it back,
  or, after `Config::person_writer_park_ms` (a day by default; 0: never), any join of that
  device. A reclaim after that is told when its lease ended (`Joined::prev_ended`) and never gets
  that writer back.
- **Reconnect:** `Joined::lease` goes to the client; its reconnect names it
  (`JoinOptions::reclaim`). When the lease is still the writer's, the join takes it back
  (`Joined::kept`), closing a connection that still holds it first, under the session lock
  (`Joined::replaced`). Otherwise it closes nothing and says when that lease ended
  (`Joined::prev_ended`). With a device key a bare `prev` closes nothing.
- **No forked line.** Every op is made by the session's own doc at the writer's next clock, and
  leaves the session only after its change is durable; clients send hunks, never ops. Own
  replicas (`Participant::own_replica`) never take part; agents keep their own reuse.
- **The device key is not a security boundary.** It only chooses among the authenticated
  person's own free writers; the host may take it from the client and scopes it to the person
  by the pid it stamps. The kit stores a keyed tag of it (under the doc's hash key: a purge
  rotates it, and each person and device draws one new writer after a purge).
- **Attribution is unchanged:** the writer's owner row is the person's pid; author, `via` and
  `on_behalf_of` are per change.
- **Rows:** `client_kinds` kind 2 (`PersonWriterRow`), no format bump, and only for a writer
  that a connection with edit rights held (a viewer's writer gets one when it gains them; rows
  stay for good). They ride in
  transactions the session opens anyway (a change's commit, the session's close); a join and a
  leave open none. An older kit (v0.10.2 on) never reuses or hands out such an ID and copies the
  rows on a rewrite (`tools/n1` `node-both`).
- **A native document (the native engine Beta): the store is the device.** A person's (or App
  guest's) join with no device key on a native document takes the store itself as its device,
  so the person keeps one writer across sessions on this store: a stateless join
  (`Session::join_shared`, a command-line verb) at once; any other join after a clean
  `Session::release`, or once a parked writer's `person_writer_park_ms` is over. A host that
  sends a device key gets its own device as above. Yrs documents: unchanged.
- **A copied or restored store never continues a writer's line.** Native peers detect a
  writer's change sent again with other content only above their stable point, so the kit
  makes it impossible instead: the store keeps an incarnation, and an open draws a new one
  (every person then takes one fresh writer on that store) when the last opener didn't close
  the store cleanly (a process killed or stopped, or a backup or copy taken while it was open), when the store file
  isn't the recorded one (another file or another path: a copy, a move, a restore written as a
  new file), or when the incarnation is missing. The same open retires every other writer of a
  native document a join could reuse (an agent's, a person's on a host's device), as a grouped store's
  recovery does: their tags don't follow the incarnation, so a restored older store would otherwise
  continue their lines. A document on the standard engine keeps its writers (its changes never leave
  the store). A host sees nothing but one fresh writer per person and per agent;
  each keeps its name (blame and the doc's owners name the same participant). **Restore a native store as a new file** (copy it to a new file and move that
  into place), never by writing over the live file in place: a cleanly closed backup written
  over the same file is the one case the store can't tell from itself. A refused re-sent
  change, where it is detected, is `MPC-E183` `native_equivocation` (exit 2), the engine's
  code beside it.

### Connection ids

A writer goes from one of a person's connections to the next (above, and for a person on a native
document). A client recognises its own changes by an id, so the id it is told is **the
connection's, not the writer's**: `Joined::wire_id`, one for each connection, never another's in
that document, and never a writer's there (nor is a new writer's ever one a connection goes by,
while the document still holds a mark of it).

- **A host tells its client `Joined::wire_id`** (`welcome.client`), and passes the same number back
  as `prev`. `Joined::client` stays the writer. For an agent, an own replica, a host that sends no
  device key and a writer's first connection the two are equal; from a writer's second connection
  on they differ. A host that tells its clients the writer lets a tab that slept past its park
  take the next connection's changes for its own unanswered edit, and the person's words go.
- **A reclaim that keeps its writer keeps its id** (`Joined::kept`) while the document stays
  loaded, and after a restart when the writer's last change was made under it and `prev` names it.
  Otherwise the connection has a new one; its client settles its edits under both.
- **The store remembers** which connection made which change: one small row (a mark) in the
  transaction of a connection's first change on a writer others have had, so `since` answers
  after a restart what it answers before. Marks whose changes are all older than the live window
  (`Config::live_window_events`) go with the next one written: a document holds at most one for
  each such change in the window and two for each writer, however many visits it has had. When a
  document's log is compacted into its snapshot, who made the changes still in the window is kept
  too (one row for each run of one writer's changes, gone once the window is past it). Past the
  window `since` is refused `MPC-E112` as ever: the client takes the whole text and tells its
  person of an edit nobody answered.
- **Client 0 is nobody's.** A change has it when nothing says which connection made it: one that
  only deleted, by a person with several writers, in a log that an older kit compacted. Its own
  client then reports a landed deletion as unanswered; a guess could make another's change pass for
  a person's lost words.
- **No format bump.** A kit before this one opens the store, reads the marks as nothing it knows
  and keeps them. It hands out none of the writers this kit gave a person (their rows read as a
  later layout to it), so its changes are under writers of their own. A document from before has no
  marks: its changes carry the writer's id, which is what their connections were told.

Where the **connection** shows, and where the **writer** does. Never compare one with the other:

| The connection (`Joined::wire_id`) | The writer (`Joined::client`) |
|---|---|
| `ChangeEvent::client`: subscriptions, `events_since`, what `edit_at_base` returns | `Joined::client`, `WriterLease::client` |
| `Device::client` and the `client` of every roster event (carets, selections, ranges) | the log's entries (`LogEntry::client`) |
| the watch's `WatchChange::client` and `WatchRefusal::client`; on the wire every `client` | blame and the document's owners (`DocStore::clients_of`, `client_owner`) |
| `prev`: `JoinOptions::replacing`, `Session::join_replacing` | `Session::writer_tag`, the tag of a minted key |
| | `AuditEvent::Joined::client` and the other audit events |

### The writers cap

Every writer stays in a doc's state for good, and each costs memory in every loaded copy of the
doc. `Config::writers_max` (default 0: no cap) bounds them. The doc's writers are every client ID
with an owner row, every person writer whose row is written, and every present connection that
could write when it joined or since. A connection watching past `participants_max` can't write
whatever its rights, so its writer counts only once the host lets it in (`promote_watcher`).

- **Only a new writer is checked:** a join with edit rights, or a connection gaining them (a
  read-only join granted edit later, a promoted watcher). Reuse mints nothing and is never
  refused.
- **At the cap**, a person's join with a device key takes, in order: a free writer of that
  person and device; that person's free writer of another device (re-tagged to this one); that
  person's oldest parked writer, let go early exactly as the park expiry lets it go (its late
  reclaim keeps nothing and is told when its lease ended). An agent takes its own writer back as
  always.
- **Otherwise the connection reads only** (`Joined::writers_full`): it keeps presence, reads and
  follows changes, and every edit is refused `MPC-E908` (`writers_doc_cap`, exit 2), not
  `MPC-E102`, for as long as it stays: its writer can't change mid-connection. A reconnect from a
  device that has edited the doc before may take its writer back.
- **Never refused, always counted:** the outside participant (an outside save already happened
  on disk), the import, and a tier-0 promotion's authors (the doc's history). A promotion whose
  history has more authors than the cap lands, and the doc starts over the cap. Docs already
  over it load as they are.
- **The notice:** `AuditEvent::WritersNearCap { key, count, max }`, once per load, when the doc
  holds 80% of `writers_max`, or of `WRITERS_NOTICE_MAX` (8,192) when there is no cap, so a
  host sees the growth before any cap is set.
- **The notice that visits leave writers:** `AuditEvent::WriterPerVisit { key, pid, writers, why }`,
  once per load, when a person on a join with no device key types on a new writer and owns
  `WRITERS_PER_PERSON_NOTICE` (8) or more in this document. Each visit then adds one for good, up to
  the cap, where the document is closed to everybody new. `why` says what to do: pass
  `JoinOptions::device`. Never for a host that sends a key, for people who only read, for agents, or
  on a native document (the store is the device there).

### On-behalf edits and approvals

- The host sets `on_behalf_of: Some(person_pid)` **only** for an assistant agent acting for
  that person. It must not be empty, reserved, or the agent's own pid (`BadParticipant`).
- The change is **the agent's own**: its pid, client ID, undo stack, rate limit, and its own
  rights (the host is asked about the agent; acting for someone never widens them).
- Edits are **never held**: they apply at once like any edit. The log entry carries
  `on_behalf_of`, and the store records `Approval { state: Pending, .. }` keyed `(doc, seq)`
  **in the same transaction** as the entry. `ChangeEvent` carries `on_behalf_of`, and the
  roster's `participant.on_behalf_of` shows "agent for person".
- `join_shared` reuses a connection only for the same `(pid, via, on_behalf_of)`.
- `set_approval(conn, seq, Approved | Declined)`: only the connection's pid **equal to that
  change's `on_behalf_of`** may do it; anyone else (the agent included) gets
  `Forbidden { need: Approver }` and an `AuditEvent::Refused`. Pending → approved or declined,
  **once**: repeating the same state returns the record, the other state or `Pending` is
  `BadApproval`, and a change without an approval is `NoApproval { seq }`. It emits
  `AuditEvent::Approval { key, seq, pid, state }` (metadata only). A declined change stays
  applied: the person's `revert`, an explicit edit, a restore or the agent's undo reverses it.
  New on-behalf edits are held past the pending cap ([Revert](#revert)).
- `approval(conn, seq) -> Option<Approval>` and `approvals(conn)` (for `log --pending`) need
  read; the author and the person see their own records, everything else needs `history`.
- **`approvals --all`** (= `log --pending --all`, v0.9.2): every approval record, settled ones too
  (approved, declined), newest first; `approvals` alone stays pending-only (the pending-approvals
  row). Bind it to `log(LogQuery::default().with_settled())` (`LogQuery::settled`); tier 0:
  `BlobSession::log` keeping the entries with an `approval`, newest first.
- `Approval { state, by, at_ms, author, on_behalf_of }` survives compaction (the log entry may
  not).

**What is per pid and what is per connection:**

| Per participant (pid) | Per connection | Per doc |
|---|---|---|
| rights (asked on every call), undo/redo stacks, edit rate limit, "contributors since last read", roster entry | client ID, caret, viewing range, visibility, idle timer, hold, subscriptions | read bases |

### Turns

A **turn** is the id of one agent step, which the host passes on each write call so a view can
group one agent run's changes ("Atlas changed the title, +4 more"). It is the host's, never the
kit's:

- **The host computes it, server-side.** K2's is `"t:" + 16 hex of sha256(session ‖
  registered_at) + "." + turn_seq`. It is never read from a client's request, and it is `None`
  for people and shells. The kit stores and reports it as given and compares it only for
  equality.
- **The type:** `Turn::new(&str)` (`k2_mpc_base::Turn`): 1 to 64 bytes of printable ASCII with
  no spaces, else `BadTurn`. It is `Copy`, so the options that carry it stay `Copy`.
- **Per call, never per connection.** Agents share one connection per participant, so the turn
  rides on each call's options. `None` is the default everywhere, and the kit never makes one up.

| Entry | Option |
|---|---|
| `run_tool_with` (edit verbs, a pack's verbs, a table's text edits) | `ToolOptions::turn` |
| `edit_with_options`, `edit_ops`, `edit_ops_with`, `edit_at_base` | `EditOptions::turn` |
| `replace_text_with_options`, `write_base_with_options` (new; the `_with(policy)` forms call them with no turn) | `WriteOptions::turn` |
| `undo_with`, `redo_with` (text and structured) | `UndoRequest::turn` |
| `revert_with`, `restore_with` (new; text and structured; `revert` and `restore` call them with no turn) | `HistoryOptions::turn` |
| `write_base_grid`, `write_live_grid` | `GridWriteOptions::turn` |
| tier 0: `write_with`, `write_bytes_with`, `restore_with` (new; `write`, `write_bytes`, `restore` call them with no turn) | `BlobWriteOptions::turn` |

`BlobSession::run_tool` takes `ToolOptions` too, but none of its verbs records a version, so
there is nothing for a turn to go on.

**Where it goes:**

- **The change record,** in the change's own transaction: `change_turns` `(doc, seq)` for a
  live change, `blob_turns` `(doc, version)` for a tier-0 version. Every change of one call (an
  undo of several steps) gets the call's turn. A change without one has no row.
- **Change events:** `ChangeEvent::turn`, on the push and on `events_since` (read back from the
  store, so after a restart too).
- **History:** `ChangeInfo::turn` (`log`, `change`), `BlobVersion::turn` (`versions`) and
  `BlobLogEntry::turn` (`log`).
- **Not to an App viewer**: its events, log and versions carry `None`. A host's turn ids
  are the same in every doc, so they would link an agent's run across docs where its handles
  can't.

**Erasure clears it.** A participant's erasure (`PurgeScope::Participant` on a live doc,
`erase_participant` at tier 0) removes the turn of every change they made **and** of every
change an agent made on their behalf, in the erasure's own transaction: a turn links changes into
one agent run. A content purge leaves turns, as it leaves authors and times; a turn holds no doc
content. A deleted tier-0 version's turn goes with it.

**Older kits (N−1).** Both tables are additive, with no format bump, created by the first change
with a turn, on the terms of `client_kinds` and `live_copies`: a store without them reads as "no
turn". An older kit reads and writes the store as before (its changes get no rows), refuses a
store-file rewrite, and so a purge or an erasure, before changing anything
(`StoreError::NewerData`, `MPC-E502`, the table named), and leaves a deleted doc's rows, which
every open here removes (`sweep_orphans`). A row of another layout reads as no turn.

### Verbs

A change a **pack's own verb** made carries the verb's id, so a view can say what was done
("Atlas moved a shape") and blame can say how. The id is the verb's name as the pack declares
it (`PackVerb::name`): `shape move`, `replace-section`. The kit sets it; a host never passes one.

- **Set when a pack verb runs through `run_tool` / `run_tool_with`:** a structured edit verb
  (`PackVerb::structured_edit`) and a text pack's own edit verb (`PackVerb::edit`).
- **`None` for everything else:** a raw write (`edit_ops`, `edit_with_options`, `edit_at_base`,
  `replace_text`, `write --base`), the kit's own tools (`sed -i`, `append`, a table's text
  edits), an outside save, an undo, a redo, a revert, a restore and the import.
- **`via` is unchanged:** it stays the participant's client (`cli`, `tab`), never the verb.

**Where it goes:** the change record, in the change's own transaction (`change_verbs` `(doc,
seq)`; a change without one has no row), `ChangeEvent::verb` (the push and `events_since`, read
back from the store, so after a restart too) and `ChangeInfo::verb` (`log`, `change`). An App
viewer sees it as everyone does: it names the pack's verb, never a participant. On a tier-0 doc,
a version a file type's own verb made carries the verb the same way
([Verbs on a blob doc](#verbs-on-a-blob-doc)): `blob_verbs` `(doc, version)`, read back as
`BlobVersion::verb`, `BlobLogEntry::verb` and `NodeBlame::verb`; a version no verb made has none.

**Erasure clears it, as it clears turns.** A participant's erasure removes the verb of every
change they made and of every change an agent made on their behalf, in the erasure's own
transaction. A content purge leaves verbs, as it leaves turns, authors and times.

**Older kits (N−1):** `change_verbs` and `blob_verbs` are additive on the terms of
`change_turns` (above): each created by the first change (or tier-0 version) a verb made, read as
"no verb" without it; an older kit reads and writes the store as before, refuses a rewrite with
`MPC-E502` naming the table, and leaves a deleted doc's rows for an open here to remove.

### Author kinds

A change's record can say **what kind of participant made it**: `ChangeInfo::author_kind`, an
`AuthorKind` (`person`, `agent`, `app`, `external`, `restore`, `import` or `system`). It is the
kind the host stamped on the author when they joined (`Participant::kind`), so an agent acting
for a person is an `agent`; the kit's own writers are `import` (the doc's import) and
`external` (an outside save). A person's restore is a `person`'s change of kind `restore`.

**This release reads and keeps the kinds and records none (an internal switch, off).** A
session records a change's kind only with an internal switch on, off by default: every host's
config records none, so a store written by default holds no new table, and the previous release
rewrites, purges and erases it as before. What a store already holds (written by a build with
the switch on) is read and kept: `log` and `change` give it, blame gives it per line
(`BlameLine::author_kind`, and `author-kind <kind>` in the porcelain form), a rewrite copies it
byte for byte, and a demotion carries it to the live log's rows (`demoted_changes`, read as
`DemotedChange::info`).

- **Unknown is `None`, never a guess:** a change made before kinds were recorded, by a kit that
  doesn't record them, or while the switch is off. A row this kit can't read (another version
  or kind, a later kit's) reads as `None` too, never as damage.
- **Where it goes:** `change_author_kinds` `(doc, seq)` → two bytes (version 1, the kind's code),
  in the change's own transaction; `demoted_author_kinds` `(doc, n)` for a demoted doc's live
  log. The change record itself keeps its bytes.
- **Erasure and purge keep it.** A row holds only a kind code: no pid, no content, nothing that
  links one doc's changes to another's. A participant's erasure renames the author to its
  pseudonym, and the kind stays (unlike a turn, which an erasure clears because the host's turn
  ids link an agent's run across docs).
- **An App viewer sees it** as the roster shows each participant's kind: it names a kind, never
  a participant.
- **Not on the live wire yet:** `ChangeEvent` has no kind of its own.

**Older kits (N−1):** both tables are additive on the terms of `change_turns` (above). A store
written with the switch off has neither, so nothing changes for an older kit. One that holds
them (the switch on) is read and written by an older kit as before (its changes get no rows),
which refuses a rewrite, and so a purge or an erasure, with `MPC-E502` naming the table, and
leaves a deleted doc's rows for an open here to remove. That is why the switch is off in every
host's config.

## Rights

`Rights { read, edit, history }` (`#[non_exhaustive]`): `Rights::none()`, `read_only()`,
`editor()` (read + edit), `full()` (read + edit + history), and `.with_history(bool)`.
**History is never implied** by read or edit; the host grants it explicitly (owner
and editors by default, not App guests or read-only shares). It gates the history reads
(`versions`, `log`, `diff_version`, `show`; blame later), `restore` (with edit), and other
people's approval records. `revert` needs edit and is allowed for the change's author, the
person it was made for, or an owner (`Rights::owner`; refused as
`Forbidden { need: AuthorOrOwner }`: "only the author, the person it was made for, or an owner
can revert this").

- The host is asked on **every** call, for the connection's pid: read for every call, and
  edit on every edit call (`edit`, `edit_with`, `replace_text`, `write_base`, `undo`, `redo`,
  `revert`, `restore`, `name_version`, `set_cursor`), and history on history reads.
- A refusal returns `Forbidden { need }` and emits `AuditEvent::Refused { pid, action, need }`.
- A pid found without read is removed on the spot, with **all** its connections
  (`Left { reason: RightsLost }` for each), and their subscriptions close.
- `recheck_rights()` asks once per pid and returns `RightsChange { pid, rights }` for each pid
  whose rights changed, so the host can tell its tabs they went read-only.
- `SessionManager::recheck_rights() -> Vec<(DocKey, RightsChange)>` does that for every loaded
  doc, text and tier 0, sorted by doc. A session whose re-check fails is skipped and reported
  as `AuditEvent::RecheckFailed { key, error }` (the others are still re-checked); one that
  closed meanwhile (unloaded, released, deleted) is skipped silently.

## Reading

`read(conn)` → `ReadResult`:
- `bytes`: the file's bytes now (`pack.encode`, with BOM and CRLF restored);
- `text_by_root`;
- `version`;
- `contributors_since_last_read`: other pids that changed the doc since this pid's previous
  read (through any of its connections), oldest first, excluding the import. On a first read,
  it covers changes since the session loaded;
- `render_failed`: `None`, or the pack's error when it can't render the doc as its file now;
  `bytes` are then the file as last synced, not the doc's
  ([When the file can't be rendered](#when-the-file-cant-be-rendered)).

Every read records a **read base**: that version's text, valid for `write_base`. The cache
belongs to the doc. It keeps the last `read_bases_max` (64) versions, each for
`read_base_ttl_ms` (30 min), and at most `read_bases_max_bytes` (16 MiB) in all. The live
version and any stored version (import, automatic and named versions) are always valid bases;
an unknown or expired base is `BaseExpired`, exit 8.

### A keyed doc's live view

A structured call on a keyed doc that isn't a table (a deck, a board) costs what it touches,
not the whole doc:

- **The live view.** The session keeps the doc's keyed state (what a pack's structured verb
  reads as its `View`) in step with every change: built once on first need (O(doc), the first
  call after a load), then handed to each verb without a copy. A change keeps it from its
  applied stream: a map op sets or removes its key (O(log n)); a list op (insert, move,
  delete, restore, set, drop) is replayed on the list from its positions before and after (no
  element read; the elements after the position shift); a text root the change touched is read
  afresh (O(that root)). A list op that doesn't fit the view (a kit bug, refused loudly in test
  builds) has its list read afresh instead. A local change and an outside save keep it; a
  reload to another version and a purge drop it, to be built again.
- **No places in the view.** A list root of a keyed doc's live view carries no `places`
  (empty, as a version's view): keeping every element's place in step would need the engine's
  order after each change. Its live order and its deleted elements are exact. A move's revert
  record asks the engine for the moved element's left neighbours instead (`Doc::left_chain`).
- **The rest of a change's bookkeeping is the change's size too**: whether an element is live
  (presence, the selection a verb moves) is read from the view and the engine's register,
  never the engine's list order; whether an agent's change can cut a version before it
  is decided from the view's lengths, and the doc is copied only when it can; and
  whether a change left the doc rendering the file's bytes (the disk replica's re-sync after
  an insert, a delete, a restore or a drop) is decided by a content digest the view keeps
  (one term per rendered element, with the key before it, and per map entry): a doc whose
  content isn't the synced content isn't rendered to compare; equal digests are confirmed by
  rendering.
- **The engine's floor.** On Yrs, a change whose only op on a list root is one insert or one
  delete is planned in O(log n), from the root's slot index (`engine/slot_index.rs`: its
  slots in array order, kept by every change the doc makes, built from one full read the first
  time). Any other list change (a move, a set, a restore, a drop, several ops on a root)
  still costs the engine O(the list): its plan reads every slot and register of the list
  (`engine/structured.rs`, `ListPlan::new`). The list's order is rebuilt on the next read of
  it (a move's revert record asks for it). The kit's own work is the change's size; the
  test-only counts keep the two apart (`take_entry_visits`, `take_engine_visits`).
- **Read bases without copies.** A structured read records its version as a base (as above)
  without copying the doc. While any read base lives, the session keeps the reverse of each
  change since the oldest one (each map key's value before, each list op as applied, each
  re-read root's content before); a verb that names positions at an older base (`#N` under
  `--base`, R-1) gets that version rebuilt from the live view (O(doc), only then). Bases are
  kept and counted as before (the doc's size per base against `read_bases_max_bytes`); the
  journal's ops and roots count against the same bound, oldest bases first.
- **The size limit's count** (for the keyed size limit, below) is taken from the view's lengths
  and kept by every change, never recounted.
- **Tables are unchanged**: their read verbs render the file (they print and take line
  numbers), and their views and read bases are read from the engine as before.

### Verb state

A pack's structured verbs often need more than the doc's keyed state: a timeline's verbs need
each track's items in start order, and scanning every item on every call makes a move cost
the whole doc. A pack may keep such a **verb state**, and the kit keeps it beside the live
view of a keyed doc that isn't a table:

- **`Pack::verb_state_build(&View) -> Option<Box<dyn VerbState>>`** builds it from the live
  view. Default `None`: the pack keeps none, and nothing changes for it. `VerbState` is any
  `Send + Sync + Debug + PartialEq` type (a blanket impl), with no interior mutability: the
  kit hands it out as a shared borrow under the session's lock and changes it only through
  the change hook. The kit builds it the first time a structured verb (the pack's or the
  kit's) runs on the doc, under the session's lock, before the verb.
- **Verbs read it** through `VerbCtx::verb_state::<T>()`: a read-only borrow, at the version
  the verb runs on. `None` when the pack keeps none (or none of type `T`), for a table, and
  outside a session call.
- **`Pack::verb_state_change(&mut dyn VerbState, &[Applied], &View) -> bool`** keeps it in
  step. The kit calls it on **every** change to the doc, in the change's commit, before any
  verb runs again: the pack's and the kit's verbs, a host's edit, an outside save taken in
  by key, an undo or a redo, a restore or a revert. `applied` is the change's applied ops
  (a list op with its positions before and after, a map op with its value before and
  after), the view the doc after it. `true`: the state is the one a fresh build from the view
  gives. `false` (the default) drops it, and it is built again on the next verb.
- **Dropped with the live view**: a reload, a purge or an erasure, a text root merged from a
  file (no stream), a session that closes (a demotion, an unload). Never stored, never on
  the wire: it is built again from the doc.
- **Checked in test builds** (and with the `differential` feature, as the live view and the
  view index are): after every change and at every hand-out the kit compares the kept state
  with a fresh build, and a difference fails loudly (an assertion), naming the doc, the
  version and the change (an outside save, or a change made through the session). The plant
  `differential::VerbStateMutant::OutsideSaveSkipped` shows the compare catches a change
  source that doesn't keep it; `differential::take_verb_state_builds` counts the states the
  kit built to keep (one per doc while the hook keeps it).

## Editing

Every edit call is **one atomic change**:
- inserted text is normalised by the pack;
- it is applied as the connection's client ID;
- it is appended to the store in **one durable transaction before the call returns** (at the
  default commit durability; with grouped commits, in one transaction that is durable with its
  group: [Grouped commits](#grouped-commits)).

It returns `EditResult { version, changed: Vec<LineRange>, lines_added, lines_removed }`. The
`(+a −r)` counts match a line diff. A call that changes nothing returns the same version and
an empty `changed`.

| Call | Use |
|---|---|
| `edit_with(conn, root, f)` | **Read live, compute, apply, atomically.** Runs `f(&live_text) -> Result<String, E>` under the session lock, diffs to minimal hunks, and applies them as one change. Returns `Ok(None)` when nothing changed. `f`'s error comes back as `EditWithError::Compute(e)`, and refusals as `EditWithError::Session(_)`; nothing is applied in either case. |
| `edit_with_options(conn, root, &EditOptions, f)` | `edit_with` with the host's [claim policy](#the-claim-policy-on-edits) and a version guard, both checked **under the session lock** (as `run_tool_with` does for edit verbs). `EditOptions::new().policy(p).if_version(v)` (`#[non_exhaustive]`; defaults `Ignore`, no guard). A doc no longer at V gives `EditWithError::Session(Stale { expected, actual })` and nothing applies; the version is checked before the backlog, `f` and the claims. A host's own edit route (a tab's save, a CLI's direct edit) passes the version its text came from and needs no text comparison of its own. A whole-text replacement: `|_| Ok::<_, Infallible>(new_text)`. |
| `edit(conn, Vec<Edit>, if_version)` | Hunks in byte offsets, at most one `Edit` per root. With `if_version: Some(V)`, a doc that has moved past V gives `Stale { expected, actual }` and nothing is applied (the same check as the edit verbs' `--if-version`, amendment 14). Invalid hunks (out of range, inside a character, overlapping) change nothing. |
| `write_base(conn, root, base, text)` | `write --base V`: `merge3(text at V, text, live)`, **by whole lines** (v0.9.7.1). Applies only what the caller changed since V. Two changes touching the same line (or inserting at the same point) → `Conflicts(Vec<Conflict>)` and nothing applied: a write never merges inside a line, so two writers changing different words of one line conflict and the second re-reads and retries; changes to different lines, adjacent or not, both land; two different appends at the end of the text both land, the live one first (rule O5). The final line break follows the side that wrote the last line, so no two lines are ever joined (the v0.9.7 limitation at the end of the text is gone). Each `Conflict` gives its lines in the base, the writer's text (`ours_lines`) and the live text (`theirs_lines`); `WriteOutcome::refusal_at(base, current)` is the agent's refusal (re-read version `current` with `cat`, write again with `--base current`). Unknown or expired V → `BaseExpired` ("re-read and retry"). Up to v0.9.7 the sides were diffed to the character, and two lines sharing their first characters could merge "cleanly" into one garbled line. |
| `replace_text(conn, root, text)` | Make a root equal `text` through a minimal diff. Last-writer-wins for that root: for people who mean "replace whatever is there" (`write --base live`). |

### Grouped commits

`StoreSettings::with_commit_durability(CommitDurability)` chooses when a commit waits for the
disk. `CommitDurability::Immediate` (the default) is the promise above: every change is on disk
when its call returns. `CommitDurability::grouped(max_changes, max_ms)` (1 to 1,024 changes, 1
to 10,000 ms; outside them `StoreSettingsError::GroupOutOfRange`) trades that for speed: one
commit waits for the disk per group instead of one per change. `capabilities` lists
`store_commit_grouped`, `store_commit_max_changes` and `store_commit_max_ms`.

**Changing it live.** `SessionManager::set_commit_durability(CommitDurability)` changes the
setting with no restart (a host's "every change on disk" or "grouped saves" toggle). Every
change before the call is made durable first, as by `flush()`; after it, at `Immediate` every
change is durable when its call returns, and grouped, changes group under the new bounds from
the next change. A change in flight on another thread commits wholly under the setting it began
with. A switch to grouped sets the grouped open mark (below) in its own commit; a switch to
`Immediate` removes it, as a clean close does. Refused `Released` on a released manager, and
`MPC-E526` `store_recovering` (retry after the next tick) while a commit that failed at the disk
waits for the store's reopen. `SessionManager::config_now()` gives the config with the setting
in effect, for `capabilities`.

**What a person or an agent is promised, grouped:**
- **Acknowledged** (the call returns `Ok`): the change is applied, visible to every member and
  placed in the store's one order of commits. `EditResult::durable` says whether it is on disk
  yet.
- **Durable**: with its group, at most `max_changes` changes or `max(max_ms, the tick period)`
  later (the session manager's `tick` makes a group that waited `max_ms` durable), and at once
  at a **barrier**: a commit something outside the store depends on. The barriers: the file
  write-back (the store is durable before the file is written, so the file is never ahead of
  it), a blob doc's write-back, a native cut, a delete, a purge, a demotion or promotion, a
  rewrite, and a close, unload or release. `SessionManager::flush()` makes everything durable
  now (what an agent that must know its change survived asks for), and
  `SessionManager::durable_through()` gives the store's commits on disk.
- **After an abrupt stop or a power loss** the store reopens as a **prefix** of its commits,
  across every doc: it loses at most the last group, never a change while keeping a later one,
  and never part of a change.
- **No version is given out twice.** Each doc keeps a seq floor in the store, past every version
  it gave out; the floor is raised, in a commit that waits for the disk, at most once per
  `max_changes` changes. An open after a grouped opener's unclean close is a recovery: it
  records the versions between the doc's newest kept change and its floor as lost, and every
  writer of a native document a later join could take back (an agent's, a person's on a device) is
  retired, so every writer after it there is fresh. The document's next version is past every lost
  one; a `write --base`, an `events_since` or the live window from a lost version is refused
  `MPC-E112` `base_expired`
  (exit 8): read the doc again and redo the change at the version read. A blob doc's versions
  keep a floor of their own, and a `--base` at a lost one is refused the same way. The floor
  covers the kit's versions. A later update of the native engine adds its part: after a
  rollback, the native engine refuses state from before the reload.
- **A commit that fails at the disk** while grouped loses the commits not yet durable, while
  the live docs still hold them. Until the session manager's next `tick` or `flush`, every read
  and write of that store's docs is refused `MPC-E526` `store_recovering` (exit 1: retry). The
  tick then reopens the store at its durable state (`AuditEvent::StoreRolledBack`), reloads
  every live doc from it (`AuditEvent::RolledBack { key, lost_from, durable_seq }` each), and
  closes every connection with `LeaveReason::RolledBack` (wire `rolled_back`): each joins again
  and reads the doc again, on a native document under a fresh writer (its lost changes may have
  reached others; on the standard engine no peer holds any, so a person's or agent's writer is
  theirs to take again). A blob doc's session is closed and reloads at its next open.
- **One document's damaged rows.** An open, a recovery among them, never fails for one document's
  row that doesn't decode, nor for a key in the store's own table it doesn't know (a later kit's):
  the others work, and that document answers for itself when it is loaded, `MPC-E503`, its file
  left as it is. A snapshot that doesn't decode: its newest version is what its log and its changes
  say, and the versions past that up to its floor are lost. A floor, or a lost range, that no
  document can have: the document is refused wherever it is loaded or given a version, at every open
  after too.
- **An older kit and a store that lost a group.** A recovery that recorded lost versions, or met a
  document whose own can't be told, stamps the store's features word with `FEATURE_SEQ_FLOOR`: a
  kit without the seq floor refuses the store at open, `MPC-E502` `store_newer`, rather than give a
  lost version out again. A grouped store closed cleanly, or one that never lost a version, stays
  readable by older kits.

### Which to use

| Caller | Path | Why |
|---|---|---|
| **Edit verbs** (`sed -i`, `patch`, `insert`, `append`, `replace-section`; the text tools) | `edit_with` | The verb computes on exactly the text it changes. Nothing can slip in between. |
| **Clients sending hunks** (positions from a read or an editor) | `edit` + `if_version` | Positional hunks are only right at the version they were computed on. `Stale` means re-read and recompute. |
| **Whole-file rewrites from an older read** (`write --base V`, `cat … \| tool \| write`) | `write_base` | The caller's changes since V merge with everyone else's, and overlaps are reported, never overwritten. |
| `--base live` | `replace_text` | Deliberate last-writer-wins. Agents get a warning from the host. |
| **A host's direct edit route** (new text computed from a read at V, under the host's claim policy) | `edit_with_options` | Both checks inside the lock: nothing lands between them and the apply. |

### Writing a BOM file

The doc text never holds a byte-order mark; the codec writes it back (`TextFilePack`: BOM and
line endings restored). `cat` prints the file's bytes, **BOM included**, so an agent that
pipes `cat` into `write` sends a body starting with U+FEFF. When the doc's codec writes a
BOM in front of that root (`Pack::writes_bom(root, codec)`), `write --base V` and
`write --base live` (`write_base`, `write_base_with`, `replace_text`, `replace_text_with`)
take **that one leading U+FEFF** off the body before merging, so the file keeps exactly one
BOM. Without a BOM in the file, a leading U+FEFF is the caller's text and stays. Other edit
calls are unchanged (their text never comes from `cat` whole).

`Pack::writes_bom` is a provided method: `TextFilePack` reads its settings; the default, for
a pack whose schema is one text root, encodes that root empty with the codec and checks for
the BOM's bytes (`codec::text_file::BOM`). So a pack delegating to `TextFilePack` (Markdown)
or with its own BOM-writing encoder (a text pack) needs no change.

`edit_with` rules: `f` runs **with the session locked**. It must be bounded (no I/O; regexes
with size limits) and must not call back into the kit. A panic in `f` is re-raised to the
caller after the lock is released, so the session stays usable.

After an edit, the connection's caret sits at the end of its last hunk.

Failure handling: if the store write fails, or the engine reports the in-memory doc
**poisoned** (`DocError::Pending`: an apply left unresolved dependencies, failed or panicked
after decoding), the session reloads from the store, so memory again matches what is durable.
A poisoned doc is never encoded, compacted or written back from. Carets, views and undo history are reset
(`AuditEvent::Recovered`). If the reload also fails, the session closes (`Broken`).

## Undo and redo

Undo follows the kit's undo spec v1.8 (`docs/SPEC-UNDO.md`, U1–U23, O0–O5, O4a, I1),
implemented once in `session/undo.rs` over the applied-hunk stream.

- **Own batches only, per pid** (U2). One edit call (or verb, restore, revert) is one batch; a
  pid's tabs, devices and CLI calls share one stack. Undo never reverts another pid's change.
  `kit:import` and `kit:external` changes are on no stack (U4): `restore` or `revert` reverse
  them.
- **Regions are canonical hunks** (U8): a `sed -i` touching lines 3 and 300 is two regions.
  Each region keeps its text before and after the change and its bounds, carried through every
  later change like a caret (an insertion exactly at an edge is pulled inside; a deletion
  across an edge **taints** it, U9). Two regions of one batch that come to touch keep an
  insertion at their shared edge in the left one only (m-d).
- **Undoing a region** merges two **exact hunk sets** on its `after` text (U10, v1.7): ours,
  the inverse of the change's own hunk, and theirs, every later hunk that touched the
  region's window, carried at element identity (`text::merge::merge3_hunks`). No string is
  diffed: in repeated text a diff can't tell another participant's identical element from
  the region's own (the re-diff finding), so **undo, redo and revert never remove an element they
  didn't write** (U10a). `at_end` holds only when the region ends at the root's end **and**
  the root was non-empty after the change (the merge's base, U10, m11). Within a step,
  regions apply back to front, and a clean region applies the merge's own hunks.
- **Provenance, by root** (v1.8, U23; `session/prov.rs`). Undo, redo and revert put text back
  as **new elements** (new IDs, the undoer's change, U18a) that record the **root** they
  restore: the element they put back, or its own root if that was itself a restoration
  (never a chain). Every other element (edits, `write --base`, `replace_text`, `restore`, the
  import, outside edits) is its own root. A region keeps the roots of its texts, and theirs
  is read off the live window **by root**: scanning it left to right, an element whose root
  is base element *i*'s counts as base element *i* when *i* is past the last one counted;
  every other element is foreign. So text someone removed and put back is the region's
  again: when b edits inside a's region and then undoes it, **a's undo applies**; and an
  undo removes only elements whose root the change it reverses inserted (U10a). O4 takes a
  change once only when both sides make it with the same range **and the same roots** (a
  fresh `X` typed where the undo would put `X` back is not that `X`); **O4a** refuses
  (`Overlap`) to put back a root that is live, so at most one live element has any root
  (I1, asserted in debug builds). The session keeps a map of every live element's ID and
  root (chunked runs; a change costs O(chunks) to find its place and O(one chunk) to splice,
  never O(doc)) and an index of the live restored elements by root; both are built from the
  engine and the store's `provenance` rows on first need after a load (O(doc), once), then
  kept exact by every change; an outside edit or a reload drops them for a rebuild. Only
  the kit stamps provenance: no API takes a root, and nothing from a client ever does.
- **Conflicts** are `ConflictRegion { root, range (live bytes), lines (1-based), kind: Overlap |
  Taint | Erased, base, ours, theirs }`: one per region, never a sub-range (U11).
- **Redo** (U17) reapplies exactly the regions the undo applied (skipped ones are not redone).
  A new batch by the pid clears their redo stack (U7). Undo and redo are themselves not new
  undoable batches.
- **Bounds** (U6): `undo_depth` (100) batches per stack and `undo_max_bytes` (4 MiB) per pid
  per doc, both stacks together; that pid's oldest batches go first. Stacks survive leave and
  rejoin, and are lost on unload, recovery and restart. Since v0.24 the bytes are the ones
  held: each batch's slot, its regions' slots, and what each region holds at its capacity (its
  texts, hunks, shapes and roots). A kept batch is trimmed to what it holds.
- **Person grouping** (U3, v0.9.7): an edit through `edit_with_options` or
  `edit_at_base` with `EditOptions::group(token)` (the JS client sends one per edit) joins
  its connection's **open group**, the top of the person's undo stack, so a run of
  keystrokes is one undo step. The session closes the group (the next edit is a step of its
  own) on: the group's last edit `undo_group_idle_ms` (1 s) old on the host clock (a); an
  edit not overlapping or touching the group's span (b); a space, tab or punctuation typed
  after a word character, which starts the next step (c); a newline, a step of its own (d);
  another token, no token, or any other push by the person, from any connection (e); an
  undo or redo by them (f); anyone else's change inside the span or touching it, in apply
  order (g, read off the group's batch as every change carries it). Joining composes the
  two regions into one with exact roots (`undo::compose_group`), so undoing the group is
  undoing its edits element for element; a group that undid itself (typed, then deleted)
  leaves nothing on the stack. Agents never group. Only the stack push changes: the edit
  itself, its change record and its event are as without a token.
- Applied hunks are validated and made canonical (touching hunks coalesced) before they reach
  the engine, so every carry (carets, stacks, revert records) sees the same hunks.

`merge3` is built on `diff::hunks`, which is a pure function of its input (undo spec D1–D3):
no clock, a counted work budget, a pinned tie-break. So undo, redo and `write --base` give the
same result on every machine and under any load.

### Undo modes

`undo(conn, n)` / `redo(conn, n)` are all-or-nothing; `undo_with(conn, &UndoRequest)` /
`redo_with` take `UndoRequest { steps, mode, for_person }` (`UndoRequest::steps(n)
.mode(..).for_person(..)`).

| Mode | Behaviour | Outcome |
|---|---|---|
| `UndoMode::All` (`undo`) | Plan the newest N batches newest first on a scratch copy; any conflicting region applies **nothing** and reports **every** conflicting region of the first conflicting step (U13). Otherwise all N steps apply as one store append. | `Applied { steps, result, skipped: [], blocked: None }` or `Conflicts { step, conflicts }` |
| `UndoMode::Partial` (`--partial`; a person's Ctrl+Z) | Per step, apply every clean region; skip and report the rest — exactly the set `All` would report (U14, U15). A step with any applied region is consumed (redo gets only those). A step whose **every** region conflicts is not consumed: it stays on top and planning stops there. | `Applied { skipped, blocked: Some(..) if a later step stopped it }`, or `Blocked { conflicts }` when the top step is blocked |
| `UndoMode::Drop` (`--drop`) | Remove the top step without applying it (the escape from a blocked step, m-c). It doesn't go to redo. | `Dropped { change }` |
| `for_person: Some(p)` (`--for p`) | Only batches the assistant made on behalf of `p` (U2). | as above |

Nothing to do: `Nothing`; `HistoryLost` when the pid had changes before the session (re)loaded
(U18: "lost with the session; use revert"); `ClearedByPurge` once after
`Session::clear_undo_history()` (the purge hook, U19). `UndoOutcome::exit()`: 1 when anything
conflicted, was skipped or blocked, else 0.

## Versions and history

A **version** is an engine-neutral snapshot (each root's text) at a log position.

| Cut | When | `VersionReason` |
|---|---|---|
| import | the doc is created | `Import` |
| idle | `idle_version_ms` (2 min) after the last change, on `tick` | `Idle` |
| before an agent edit | an Agent's edit changing more than `agent_version_lines` (20) lines or `agent_version_percent` (10 %) of the doc's lines (max of added, removed), in the edit's transaction | `BeforeAgent` |
| outside edit | before (when the doc moved since the last version) and after it | `BeforeExternal`, `External` |
| restore | before it, in its transaction | `BeforeRestore` |
| named | `name_version(conn, name, None)` cuts one of the live doc; `Some(v)` names version `v` (needs edit) | `Named` |

Each cut is skipped when the newest version is already at the current log position.
**Retention** (every `history_tick_ms` on `tick`): every version for
`version_keep_all_ms` (30 days), then the newest per hour to `version_hourly_until_ms` (90 days),
then the newest per day; then at most `version_max_count` (500) versions and
`version_max_bytes` (64 MiB) per doc, oldest unnamed first. Named versions are never removed.
Stored versions are always valid `write_base` bases.

**History reads** (need `history`):

| Call | Verb | Returns |
|---|---|---|
| `versions(conn)` | `log` (versions part) | `Vec<VersionInfo { id, seq, at_ms, reason, name, authors, bytes }>`, oldest first |
| `log(conn, &LogQuery)` | `log [--by P] [--since T] [-n N] [--pending] [--on-behalf-of P]` | `Vec<LogItem>`, newest first: `Change { info: ChangeInfo { seq, kind, of, author, via, at_ms, on_behalf_of, lines_added, lines_removed }, approval }` and `Version(VersionInfo)`; a version at position S lists before change S. `--pending`/`--on-behalf-of` list changes only |
| `diff_version(conn, root, from, to, context)` | `diff --version V` (`to: None` = live) | `DiffOutput { text (diff -u), differs }`; `exit()` 0 same, 1 different |
| `show(conn, version)` | `show --version V` | each root's text |

`ChangeKind`: `Edit`, `Undo`, `Redo`, `Restore` (`of` = version), `Revert` (`of` = change),
`External`, `Import`. Change summaries are written in each change's transaction and kept for the
doc's life (compaction never loses them). `approvals(conn)` keeps amendment 1's rule (own records
without history).

**Restore** (`restore(conn, version)`, needs edit and history): a version of the doc
as it is is cut, then "now → V" applies as a **new change by the restorer** (`ChangeKind::Restore`).
History is never rewritten; the restorer's `undo` reverses it.

## Revert

`revert(conn, change, partial)` (spec U22) reverses one named change (its log
position, the stable change id) days later and after restarts, independent of undo stacks.

- **The record.** Every change (edits, undo/redo, restore, revert, outside edits, the import)
  writes a revert record in its own transaction: canonical hunks with the deleted text, author,
  `on_behalf_of`, and (record version 2, store format 5) per hunk the **roots** of the
  elements it inserted and deleted. It lives in the store, so purge and the byte scan reach
  it (roots are element IDs and lengths, never content).
- **The carry** (m9: no per-keystroke work over all records). Bounds live in an **offset tree**
  per root and bias (`session/carry.rs`): a treap over the positions in order, each node holding
  the gap to its predecessor; a hunk splits by value and shifts everything after it by changing
  one gap, and collapses the positions strictly inside a replaced range with one lazy
  "collapse + taint" tag. **O(log R) expected per hunk** for R records; reading a record walks its
  parent pointers (O(log R)); taint is resolved lazily on read. The tree is built from the store
  on the first revert (or window pass) of a session — replaying the stored hunk shapes from the
  window's cut, O(L log R) — and then kept up to date by every change. Measured: about 160 node
  visits per change at R = 10^4 (115 at 10^3); p95 ≈ 10 µs in a debug build. The spec's BM (≤ 20 µs
  p95 at R = 10^5) is the ignored test `revert_carry_per_apply_r1e5` (release, compute node).
- **Applying** uses undo's region rules (U8–U11): all or nothing, or `partial` for every clean
  region (a fully conflicting revert applies nothing: `Blocked`, exit 1). A region over redacted
  text is `ConflictKind::Erased` (after a purge). The revert is a new change by the caller
  (`ChangeKind::Revert`, `of` = the change), on their undo stack.
- **Never more lenient than undo.** For the same change and live text, revert's conflicting
  regions include undo's. Undo applies the shared-edge rule (m-d) after every change, so once
  two regions of a change touch, a deletion across their shared edge taints both; the carry
  tree moves each position on its own, so at revert time a region whose carried start touches
  the previous region's end takes that end's taint (`undo::revert_regions`). It can be
  stricter than undo (a deletion across the left region's end from before they touched also
  counts); it is never laxer (a property test over random histories holds it). This is
  the spec's rule **U22a** (v1.6), exactly; the oracle implements it and the trace test
  compares it. A persisted carry keeps **each edge's** taint (v0.8.2; a carry written by
  v0.8.1 or earlier reads as both edges tainted, its conservative reading), so a restart
  changes no revert's outcome (the trace test's restart twin checks it). **Theirs** for a
  revert (v1.7) comes from replaying the record's regions through the stored shape of every
  later change (positions and lengths, kept for the doc's life): O(L) in the changes since,
  at revert time. **By root** (v1.8): the region is read by the record's roots, so a revert
  acts on the live elements whose root its change inserted: a change undone and then redone
  has its roots live again (the redo put them back), so **its revert applies** (v1.7
  conflicted), and what a revert puts back records the roots it restores. A record written
  before store format 5, or of an outside edit (its hunks are a diff of the texts, not
  element positions), has no roots: it is reverted as in v1.7, and what it puts back is
  fresh text.
- **Rights:** edit, and the caller is the change's author, its `on_behalf_of` person, or an
  owner. Otherwise `Forbidden { need: AuthorOrOwner }` (and `AuditEvent::Refused` with it).
- **The window** (a `tick` duty): records of changes newer than `revert_keep_ms` (30
  days) **or** among the last `revert_keep_changes` (10,000), whichever reaches further, plus
  every **pending** on-behalf change's; at most `revert_max_bytes` (64 MiB) per doc, oldest
  non-pending dropped first. Pending records older than the cut get their carried bounds
  persisted (so a rebuild never replays past it). Outside the window: `RevertTooOld { seq }`,
  **exit 8**, never retry; the way back is `restore --version`. Unknown positions:
  `NoSuchChange`, exit 4.
- **The pending cap:** while a doc holds `pending_max_records` (1,000) pending on-behalf records
  or `pending_max_bytes` (16 MiB) of them, new on-behalf edits (edit, `edit_with`, tools,
  `replace_text`, `write_base`, `restore`) are refused with `Held { reason: "approvals_backlog" }`,
  exit 2, until the person approves or declines some. Undo, redo and revert are not held (they
  reverse changes). A pending record is kept whatever the window says, and released to it when
  settled.

## Blame

`blame(conn, root, lines: Option<LineRange>) -> Blame` (the blame row) gives each line of a text
root its **most recent author**. Needs read and **history** (otherwise `Forbidden { need: History }`
and `AuditEvent::Refused { action: Blame }`). It only reads: nothing in the doc, the store or
presence changes.

- **Grain: the character.** The engine reports, for every live character, the client ID and
  clock that inserted it (Yrs `Text::diff_range(now, empty)`, D0's Q5, with GC on). That
  call splits blocks, so it runs on a **throwaway replica** (a full copy of the doc): O(doc),
  once per load, when the session's provenance map is built (then kept exact by every
  change); the live doc's state vector and encoded state are byte-identical after (tested).
  The map adds each character's **provenance root** (U23: itself, or for text an undo, redo
  or revert put back, the element it restores; from the store's `provenance` rows). The
  store maps a **client to its pid** (the client table: `join`, the import, outside edits)
  and a **clock to its change** (`change_clocks`: the clocks each change's inserted text
  occupies, written in the change's own transaction).
- **The rule.** A line's characters are its text **and its `\n`**: a line split by a typed
  `\n` goes to its typist, as in `git blame`. Each character carries its **root's** change
  (U18a, v1.8): the change that first inserted the element it is or restores; the line
  goes to the character with the **greatest root change id** (change ids increase in the
  daemon's apply order, so this is the true most recent, immune to host clock skew: a later
  change stamped with an earlier host time still wins; `at_ms` is shown, never ranked).
  Characters whose change isn't recorded (inserted before v0.3.0) rank below every recorded
  one. **Ties** (characters of the same root change) go to a restored character when there
  is one (the most recently restored, then the first), else to the first: a line only partly
  put back by an undo, redo or revert still shows `restored_by` (v0.9.1).
- **Undo, redo, revert** insert new elements (by the caller, in a new change), and the line
  blames to the **root**: the author, change, kind and time of the change that first inserted
  the text, with **`restored_by`** (the caller) and **`restored_in`** (the undo, redo or
  revert change) naming the restoration (undo spec U18a, v1.8). `restore` is a new edit: its
  text is the restorer's, with no `restored_by`. Blame by root works the same after a reload
  or a restart (the roots are in the store).
- **`Blame { root, version, lines: Vec<BlameLine> }`**, `BlameLine { line (1-based), text
  (without its \n), author, change, kind, via, at_ms, on_behalf_of, approval, erased,
  restored_by, restored_in }`.
  `author` is a pid, `kit:import` (the file's first content), `kit:external` (an outside
  edit), an erased participant's pseudonym, or **`kit:unknown`** (`UNKNOWN_PID`) when the
  store has no owner for the client: never a guess. `change`, `kind`, `via`, `at_ms` are
  `None` for text from before v0.3.0. Lines are counted as `git blame` counts them: a text
  ending in `\n` has no empty last line; an empty text has none.
- **`-L a,b`** (`lines: Some(LineRange { root, first, last })`): 1-based and inclusive;
  `first` must be a line of the text (`BadPosition` otherwise, also for line 0, a reversed
  range, or another root's range); `last` past the end is clamped.
- **Erasure** (amendment 7's metadata rules). `erased: true` when a purge reached the change
  behind the line (its revert record is redacted): its recorded content is gone; its id, time
  and author stay, and after participant erasure the author is the **pseudonym** (the client
  table and change summaries are renamed). The line's **text is the live text**, which a purge
  never changes: to take it out, edit it out or purge with `and_remove` (then the line is
  gone). Not known once the change's record has left the revert window.
- **Rendering.** `Blame::render(label)` prints the `git blame`-like listing a host shows (the
  change id, the author's label from `label(pid)` or the pid, `for <person>` and `(pending)` /
  `(declined)` for on-behalf changes, `(restored by <label> in <change>)` for text an undo,
  redo or revert put back, the UTC date, `[erased]`, the line number, the text):
  `7 (Alice              2026-10-27 09:20:00 2) Intro, revised.`. `Blame::porcelain()` is
  `git blame --line-porcelain`-shaped: `<change> <line> <line> 1`, then `author`,
  `author-time` (s), `author-time-ms`, `kind`, `via`, `on-behalf-of`, `approval`, `erased`,
  `restored-by <pid>`, `restored-in <change>`, then `\t<text>`. **Labels are the host's**: the
  kit only knows pids.
- **Cost.** The provenance map's range (one full copy and walk of the doc to build it, once
  per load), then one store read for the runs of text in the range (runs are per client,
  consecutive clocks and root, not per character). Budgeted on native
  (50 ms for 1 MiB); a host computes it on demand (the gutter, the verb).

**Tier 0** (whole-blob grain): `BlobSession::blame(conn) -> BlobBlame { version, current:
BlobVersion, versions, authors: Vec<BlobAuthor { pid, versions, last_ms }> }`: who set the
current version, when, through what and why, and the pointer's history summarised (how many
versions; everyone who set one, most recent first). Needs read and history.

## Presence

A reconnect that names its previous connection (`join_replacing`, Lifecycle step 3) keeps the
pid present: the old connection closes as `leave` closes it, the roster gets no `Left` and no
`Joined` for the pid.

`roster(conn)` needs read. It has **one entry per participant (pid)**, however many connections
they have. Editors come first, then viewers, then away participants; within each group the
order is by first join. Each `RosterEntry` has:
- `connections`: how many connections the pid has open;
- `participant`: as stamped on the most active connection;
- `role`: from the most active connection (latest edit or caret move). It is `Editor` when the
  pid has edit rights **and** that connection edited or placed a caret within
  `editor_window_ms` (30 s). Otherwise `Viewer`. Readers are always viewers.
- `away`: true only when **every** connection has been not visible
  (`set_visible(conn, false)`) for `away_after_ms` (60 s);
- `cursor: Option<CursorAt>`: the caret in byte offsets plus `line:col` for `follow`, from the
  most active connection that has one;
- `view: Option<LineRange>`: the lines they are looking at, chosen the same way;
- `last_edit_ms`: the latest across connections;
- `stay`: `Held` if any connection is held;
- `claims: Vec<ClaimInfo>`: their live claims, oldest first (amendment 13);
- `last_edit: Option<LineRange>`: the lines their latest change touched, where that text is
  now, from the most active connection that has one. **Not expanding** (v0.9.1): text others
  type at its edges stays out, and once its text is all deleted or replaced (an undo of it,
  someone's rewrite) it is gone; it never names a line past the doc's end. An agent's caret is at
  the end of its last edit, so agents have carets in `cursor` too.
- `devices: Vec<Device>` (v0.10.1, text docs): one `Device { client, cursor, label }` per
  connection, in join order, each with **its own** caret: the same person in two tabs or on
  two devices shows each tab's caret to the other. Empty on a grid (its carets stay per
  participant, `cell`) and for tier 0.

The roster push's `RosterEvent::Cursor` carries `client` (v0.10.1): one event per connection
whose caret changed in the interval (a connection that left with a caret: `None`), the one
whose caret is the participant's `cursor` last. When the last of them isn't the participant's
caret, one more `Cursor` with `client: None` gives it, so a consumer that keeps one caret a
participant (the last event's) holds `cursor` after every flush, as before.

Carets and views (per connection):
- `set_cursor(conn, root, anchor: At, head: At)` needs edit. `At::Byte(n)` or
  `At::Line(LineCol { line, col })`, 1-based, with columns counted in characters.
- `set_cursor_at(conn, root, version, anchor, head)` (v0.10.1): byte offsets of the root's
  text **at `version`** (a live client's `cursor` frame). Admitted as `set_cursor`; when
  `version` is behind, the offsets move through the changes since on that root (the window
  `events_since` reads) with `position::transform` and `Bias::After`, then are set as
  `set_cursor` sets `At::Byte` (off a boundary after mapping: `MPC-E114`), under one lock.
  Returns `CursorAtVersion::Set(Cursor)`, or `Dropped(CursorDrop::Ahead)` (a version ahead
  of the doc's) / `Dropped(CursorDrop::PastWindow)` (the changes since can't be read): nothing
  set, not an error.
- `set_view(conn, LineRange)` needs read. Readers use this instead of a caret.
- `set_selection(conn, Option<ElemSelection>)`, `set_pointer(conn, Option<Point>)` and
  `set_viewport(conn, Option<Rect>)` need read, for a doc's elements and its own coordinates.
  - A selection names keys of one MovableList root, at most `ELEM_SELECTION_MAX` (256,
    `MPC-E310`), each live (`MPC-E114`, which also covers a root that isn't a list). A refusal
    leaves it as it was; no keys clears it; a repeated key counts once.
  - It follows moves. After any change, a key whose element isn't live leaves every selection, and
    a selection left with none is gone. Bringing the element back doesn't select it again.
  - `Point::new` and `Rect::new` refuse numbers that aren't finite, and a negative size
    (`MPC-E114`).
  - A watcher is refused (`MPC-E305`). A selection counts as editing intent, as a caret does; a
    pointer and a viewport don't.
  - They take no version, write nothing to the store and leave no event in the live window. The
    roster carries them (`RosterEvent::Selection`, `Pointer`, `Viewport`), one per connection per
    flush, the last value, by the rule for `Cursor`.
- **Focus and range** (K2's ask; wire 3), per connection, outside
  the doc's numbering as the three above:
  - `set_focus(conn, Option<ElemFocus>)` needs read: the container this connection has in view
    (a deck's slide), `ElemFocus { root, key }`, a live element of a MovableList root
    (`MPC-E114` otherwise; a refusal leaves it as it was). It goes when its element stops being
    live. An agent's focus is also set when it takes a claim on elements
    ([Claims](#claims)) and by its verbs (below).
  - `set_range(conn, Option<ElemRange>)` needs edit, as a caret does (a reader: `MPC-E102`): a
    caret or selection inside one element's text field, `ElemRange { root, key, field, anchor,
    head }`. The field's text is the string at `<key>\x1f<field>` in `root`'s
    [composite](#structured-docs-kit-v0100) map (`Pack::composite`); the offsets are **UTF-8
    bytes** of it, on character boundaries. Refused with `MPC-E114`, the range as it was, for a
    root with no composite map, a key that isn't live, a field that isn't a string, and an
    offset off a boundary or past the end.
  - **A range sets the focus** to its element's container, so a range is never shown on a
    container out of view. With a view schema (`Pack::view_schema`, below) a unit's container
    is the one its container field names, and a container is its own; any other root's (or a
    pack's with no schema) is `Pack::container_of(root, key)` (default: the element itself).
  - **A range is never moved.** After any change that writes its field (anyone's, its owner's
    too; an outside save; a reload), or when its element stops being live, it is dropped
    (`None`) and its owner sends a new one. A change to another field or element leaves it.
  - A watcher is refused both (`MPC-E305`), as every element setter. It has no roster row, and
    no `Joined` or `Left`: subscribers see watchers only as `RosterEvent::Watching { count }`,
    sent whenever the count changes (and in every snapshot's `watching`), so a view shows "+1
    watching".
  - The roster carries them: `RosterEntry::focus` and `range`, the same on each `Device`, and
    `RosterEvent::Focus` and `Range`, by the rule for `Selection`. Within a flush a
    participant's focus comes first, then selection, range, pointer and viewport.
  - These setters take the live store's keys. **The same by address**:
    `set_focus_at`, `set_selection_at`, `set_range_at` and `claim_elems_at` take the addresses
    the wire carries (`@sld:256`, `@sld:256/sp:4`) and return what they set by address. An
    address resolves through `Session::resolve_address(conn, address)` (needs read): the one
    list root whose `Pack::key_of` takes it and whose element with that key the doc knows;
    none, or elements of two roots, is `MPC-E114`. `Session::address_of(root, key)` is the
    other way. A pack maps the two with `Pack::address_of` and its inverse `Pack::key_of`
    (default: the address is the key); the kit checks every key back, and a mapping that isn't
    one to one is the pack's bug (`SessionError::Pack`).
  - **An agent's verbs move its presence** (K2's ask). When a pack's verb run
    through `run_tool` changes elements of a keyed doc that isn't a table, the kit sets the
    acting **agent's** focus and selection, on the verb's connection:
    - **focus:** the container (through the view schema, else `Pack::container_of`, as for a
      range) of the last element the change touched,
      in the order of its ops: **the last container touched wins** (`shape move s256-2 s259-3`
      focuses slide 259; the same shapes named the other way round focus 256). An element whose
      container isn't live is passed over; with none, the focus stays as it was;
    - **selection:** replaced by the elements the change touched in the list root of the last
      one, in order, each once, live ones only, at most 256 (the last ones). A verb that only
      deleted elements leaves no selection;
    - **touched** means an op that landed (a map op through its composite element); an op with
      no effect touches nothing, and a verb that changed no element moves nothing;
    - **people are never moved:** a person's own verb leaves their presence where they put it.
      Nor is a watcher's (it has none), nor any on a table, whose presence is its own (rows,
      columns, cells);
    - **view address:** the change's primary view address (`view.address` of its result,
      "A call's result as data"), on every verb through `run_tool`, a text doc's too;
    - a raw write (`edit_ops`), an undo, a redo, a revert or a restore is no verb and moves
      nothing. Later calls (`set_focus`, `set_selection`, a claim, the next verb) override it,
      and the roster carries it at the next flush.
- **The view index** (K2's ask; `k2_mpc_base::view_index`).
  A pack that has a view declares its **view schema** once (`Pack::view_schema`, default
  `None`: no view index): the list root of its containers (a deck's slides) and of its units
  (its shapes), the unit field naming a unit's container (and the container field it matches),
  where the page size is and in what native unit, which field or list value gives each view
  field (kind, name, alt, text, hidden, editable text, placeholder; a container's title,
  hidden and layout), the one geometry field and its parts (`x,y,w,h,rot,fh,fv`), each field's
  class, and how a version's structure index maps to the same view (`BlobView`).
  - `Session::view_index(conn)` (needs read) builds the doc's `ViewIndex` at its current change
    from the live view's keyed state (no copy of the doc): `tier` live, `rev` its version,
    containers in order, units by container, back to front, each by its address. The pack
    then sets what only it works out (`Pack::view_derive`: titles, inherited boxes, fonts, a
    group's children; from the doc's carrier for a pack that keeps one, the live store winning:
    [The carrier](#the-carrier)) and the kit puts units in their containers' order and
    counts them. The index is kept by (carrier id, rev) and a read reuses it until either
    changes.
    `BlobSession::view_index(conn, version)` builds the same shape from a version's structure
    index (`tier` blob, `version` set), with the index reads' rights and refusals. `None` for
    a pack with no schema (or, on the blob tier, no `BlobView`). A schema that doesn't fit
    the doc's roots is `SessionError::Pack`.
  - **For a watch:** `ViewIndex::snapshot()` is everything but the units (with the schema:
    `ViewSnapshot::to_value(&schema)`); `ViewIndex::units_page(container, from, budget)` reads
    one container's units in pages of at most `budget` bytes of the page's compact JSON (at
    least `VIEW_PAGE_MIN`, 16 KiB; any one unit fits), and at least one unit, with `next` for
    the following page. Reading every page of every container gives the units back in order.
  - The index holds no raw digest (a container's `render_hash` is a keyed hash), and every
    name, title, alt text and text summary is cut to `VIEW_TEXT_MAX` (1,024 bytes).
  - **Derived values per unit.** Small texts only the pack works out for a unit (a scene
    object's transform as people read it, a label): the schema names them
    (`ViewSchema::unit_derived`, at most `UNIT_DERIVED_MAX`, 8, each 1 to 64 bytes of ASCII
    letters, digits, `_`, `-` or `.`, none twice and none a grid's `cell_derived` name; a schema
    that breaks this is refused as any schema that doesn't fit), and the derive hook sets them
    on each unit (`Unit::set_derived`; `Unit::derived`, `Unit::derived_value`). The kit keeps
    the declared names only, in the schema's order, each cut to `VIEW_TEXT_MAX`. They ride each
    unit of a units page (`derived`, only when the unit has one), and every change frame's
    `derived.units.<unit>.<name>`: the text the change set, or `null` when the unit has none
    any more, for exactly the values that changed (from the index before and after the change,
    `ViewChange::unit_derived`; on the last change of a flush), beside the pack's own keys,
    which the kit never overwrites. A schema that names none encodes as before.
  - **Derived values per container.** The container half of the units' derived values, under
    the same rules (a timeline track's label and kind): `ViewSchema::container_derived` names
    them (at most `CONTAINER_DERIVED_MAX`, 8), the derive hook sets them
    (`Container::set_derived`), and the kit keeps the declared names only, in the schema's order,
    cut. They ride the snapshot's containers (`derived`, only when there are some) and each
    change frame's `derived.containers.<container>.<name>`, for exactly the values that changed
    (`ViewChange::container_derived`).
  - **One unit, one container, without a page.** `Session::view_unit(conn, address)` (a nested
    unit too), `Session::view_container(conn, address)` and `Session::view_derived(conn,
    container)` (each unit's derived values, units with none left out) read the kept index;
    `ViewIndex::unit`, `container` and `derived_of` do the same on an index in hand. Each needs
    read, and gives `None` for an address the index doesn't hold.
  - **Kept through changes.** For a pack that derives by change
    (`Pack::view_derive_change`), the session keeps the index through every change instead of
    building it again: each change's applied stream says which units and containers it
    touched (an op on the element or one of its fields), whether elements came, went or moved,
    and which other roots it wrote; the next read builds again only the touched units and
    containers (and new ones), keeps every other one as the pack left it (its derived fields
    and nested units included), puts them in the doc's order, and hands the pack the index
    with a `ViewTouched` (the addresses built again, `order`, `page`, `roots`) to derive what
    changed. A change to one unit costs one unit built and one derived, plus copying the
    index (no field read, no pack call, for the rest). A pack that doesn't derive by change
    (the default, `false`) is asked once a session and built whole on every change, as before;
    so is any change the kit didn't take in order (a reload, a purge, a new carrier, more than
    4,096 elements touched since the last read). **Test builds check every kept index against
    a whole build** and fail loudly, naming the first unit or container that differs: the
    pack's derive by change must give exactly what its whole derive does. The counts
    (`differential::take_view_unit_builds`): a whole build of a 2,500-unit doc builds 2,500;
    a change to one unit's field builds 1.
  - **A geometry field that isn't the slot's** (a field of class `geometry` with no 2D
    geometry slot, as a scene's 3D transform): its change is a `move_resize` delta naming the
    field, with no box before or after. (The kit read the slot's parts for any geometry field,
    so with no slot it built no change frame.)
  - **Containers in containers.** A container's parent (`Container::parent`, by address;
    `None` at the top level), so an outliner draws the containers' tree from the index alone;
    `position` stays the flat order. The pack names its source: `ContainerFields::parent` (a
    value the kit reads is the parent's key, mapped to its address; `Src::Derived` for one the
    derive hook sets) and `BlobView::container_parent` (the parent's node key). The kit checks
    the tree when it builds the index, on both tiers: another container of the same index, no
    cycle (broken at its first container in order), at most `CONTAINER_DEPTH_MAX` (32) levels.
    A parent that fails is left out (the container is at the top level) and recorded
    (`ViewRefusal::Parent`, `ParentRefused`); a test build fails on it loudly. On the wire only
    when set: `parent` on a snapshot's container, `parent_after` on a change frame's container
    delta (`client/WIRE.md`, "Containers in containers").
  - **Placements in 3D** (`k2_mpc_base::placement`; design `docs/design/view-3d-slot-r1.1.md`).
    A pack declares a 3D slot (`ViewSchema::space`: `SpaceSlot { unit_fields, container_fields,
    space, precision }`) and places each element from its own fields with
    `Pack::view_placement` (and the doc's space with `Pack::view_space` for `SpaceSrc::Pack`).
    The kit asks once per element on a whole build, then only for an element whose placement
    fields a change wrote (which is how it names `place` deltas from ops); a placement it can't
    carry (no step, more than `PLACEMENT_STEPS_MAX`, 4, a number that isn't finite, a number in
    an `F32` slot that isn't an `f32`) is dropped and fails a test build loudly, naming the
    element. `Unit::placement`, `Container::placement`, `ViewIndex::space`; on the wire as
    `client/WIRE.md`, "Placements in 3D", says. `Placement::matrix` and
    `ViewIndex::world_matrix` compose them with a fixed pure-Rust sine and cosine
    (`placement::sin_cos`), the same bits on every host; `None` for a degenerate step or a broken
    chain, never identity. A cycle among the placements' `relative_to` links fails a test
    build loudly, naming the elements around it (a release build keeps the index, and nothing
    placed through the cycle has a world matrix). A new carrier that moves placements no frame names cuts every keyed
    watch on the doc, which then takes a fresh snapshot. Counts: `differential::take_placement_asks`.
- Stored positions are byte offsets carried through every change by
  `position::transform`:
  - before a hunk: unchanged;
  - strictly inside a replaced range: snaps to the hunk's start;
  - after it: shifted.
- Helpers in `session::position`: `line_col`, `offset`, `line_of`, `line_start`, `line_count`.
- Every surface's unit (API bytes, `line:col`, byte tools, the hunk channel, the engine's UTF-16,
  grid addresses), as `capabilities` states it: `docs/POSITIONS.md`.

## Events

`subscribe(conn)` needs read. It returns a `Receiver<ChangeEvent { version, pid, client, via,
root, hunks, at_ms, on_behalf_of, kind }>` with one event per root per change. The hunks are in the coordinates of
the text before the change. `kind` (v0.10.1) is the change record's `ChangeKind` (`Edit`, `Undo`,
`Redo`, `Revert`, `Restore`, `External`, `Import`; `ChangeKind::as_str` gives the wire's name),
the same live and from `events_since`, after a restart too.
- Each receiver queues `subscriber_queue` (1024) events. A receiver that falls that far behind
  is **cut off**: it drains what was queued, then sees the channel disconnected, and should
  re-read and subscribe again.
- Versions are consecutive, so a gap is visible.
- A subscription closes when its connection leaves, or when its pid is kicked or loses read.

Audit events `Joined` and `Left` carry both `pid` and `conn`. Claims add `ClaimTaken` and
`ClaimEnded` ([Agent presence](#agent-presence-amendment-13)).

### The roster push

`subscribe_roster(conn)` (on the session, or on the manager, which finds the doc by
connection) needs read. It returns a `Receiver<RosterEvent>`:
- first a `Snapshot { version, members }`: the `roster()` rows, each with its `Who` and rights;
- then deltas: `Joined`, `Left { reason }`, `Rights`, `Role`, `Away`, `Cursor { who,
  cursor, version }` (anchor and head, or none), on a grid `CellCursor { who, cell, version }`
  (the cell caret or selection by key, `RosterEntry::cell`, or none; v0.10.0), `ClaimStarted`
  and `ClaimEnded` (lines and the doc's version; a grid claim's too), and `Note` (a heads-up
  delivered to `to` about `from`).
- **Carets come with their version** (v0.9.7): a `Cursor`'s byte offsets (and `line:col`) are
  positions in the root's text at its `version`, and every caret in a `Snapshot` is at the
  snapshot's `version`. Both are read together, under the session lock, when the event is
  built at delivery: a caret carried through edits that landed after it was set is delivered
  at its carried place, with the version after those edits. A client whose text is at
  another version maps the caret through the changes between (`events_since`, or the
  `ChangeEvent`s it has); an edit past a caret moves nothing and sends no new event.
- **Coalesced** over `roster_interval_ms`: role, rights, away and the caret (text or cell) are compared with
  what was last told, so a caret moved ten times is one event at its last place. Joins,
  leaves, claim starts and ends and notes are recorded as they happen and **never** coalesced.
- **Delivered when the host drives it**: `SessionManager::flush_rosters()` (or `tick`, or
  `Session::flush_roster()`) at least every interval; any call on the doc also delivers what
  is due. The kit starts no thread; every timer is the host's clock.
- **Bounded**: a receiver holds at most `roster_queue` events. One that falls that far behind
  gets a fresh `Snapshot` once it has room, instead of what it missed (and every subscriber
  does when more than `roster_queue` events happen inside one interval).
- Every subscriber sees the same events in the same order. Dropping the receiver
  unsubscribes; the subscription closes when its connection leaves, or its pid is kicked or
  loses read.
- `Who` is `Who::Pid(pid)`, or `Who::Handle(h)` for an App viewer, and `#[non_exhaustive]`:
  match it with a wildcard arm.
- A participant past `participants_max` (a watcher) has no row and no event of its own; the
  snapshot's `watching` and `RosterEvent::Watching { count }` are all the roster shows of them.

### App viewers: handles, never pids

A connection whose participant kind is `ParticipantKind::App` never sees a pid, its own
included. Each pid becomes a handle, `p1`, `p2`..., numbered per doc and per viewer in the
order that viewer first sees it: the same for the same pid across the viewer's reconnects
while the doc is loaded, and independent between viewers. It covers the roster and its push,
change events, `read`'s contributors, `blame`, `log` (whose `by` / `on_behalf_of` filters take
the viewer's handles; anything else matches nobody), `claims`, `reservations`, `activity`,
heads-up notes, `write --base` conflict notes, and refusals naming someone (`Claimed.by`).
The kit's markers (`kit:import`, `kit:external`, `kit:unknown`) are not pids and pass. Tier 0
(blob) docs use the same handles: the roster, `LeaseInfo`, reads, versions, the log, blame,
approvals and `Leased.holder`. Approvals on text docs (`approval`, `approvals`,
`set_approval`) name their author, approver and person by handle too.

### Participants past the cap

A doc admits `participants_max` (32) distinct participants with presence. A new pid joining
past it **watches**: it reads and follows changes, read-only whatever its rights; it has no
caret, view or claims and no roster row (`Session::watching` counts them). Its edits, carets
and claims are refused `MPC-E305 watching` (exit 3). A connection of a pid already here is
what that pid is. When a participant leaves, nobody moves up by themselves:
`Session::promote_watcher()` (the host's call) lets the earliest watcher in when a slot is
free, and from its next call its rights are the host's again.

## The hunk channel: live edits at a base (v0.9.7)

For live tabs and app widgets: the client keeps a replica of a text root (a snapshot, then
`ChangeEvent` hunks), types locally, and sends its edits as hunks made **at a base version**.
The kit (server side) and the JS client (`client/`) apply the same rebase
(`session::rebase`), so both compute the same text.

- **`Session::events_since(conn, version) -> Result<Vec<ChangeEvent>, ErrorReport>`**:
  every event since `version`, in order (one per text root a change touched), read from the
  store, so it works after a restart. A reconnecting client replays them onto its text at
  `version`. Needs read.
- **`Session::edit_at_base(conn, root, base, hunks, &EditOptions) -> Result<EditAtBase,
  ErrorReport>`**: `hunks` are in UTF-8 byte offsets of the root's text **at `base`**;
  they are carried through every change since, in server order, and applied as one change by
  `conn` (attributed, versioned, broadcast; undoable, its authored ranges being the hunks as
  applied, `EditAtBase::hunks`).
  - **Rule 0:** one change in flight per client; `base` is the latest version it has seen,
    its own acknowledged changes included.
  - **The window** (rule 1): at most `Config::live_window_events` (1,000) changes and
    `live_window_bytes` (4 MiB) of events since `base`, all still in the revert window and
    unpurged. Otherwise `MPC-E112 base_expired` (exit 8): reload.
  - **Ties** (rule 3): two inserts at one point: the change applied first stays left; the
    client mirror (`rebase::rebase_incoming`) gives an incoming change the left.
  - **Never a bounce** for typing near someone, at the same point, or deleting what they
    deleted (rule 4 (a): deletion vs deletion is a no-op).
  - **`MPC-E111 write_conflict`** (exit 1, `details.conflicts` with the region, why, and the
    change met) only when ours **replaces** text a change since deleted or replaced, or
    **inserts strictly inside** a range a change since deleted (rule 4 (b)), under **both**
    tie-break placements (S3, r2.3): wherever a tie with others' insertions at its point put
    it, before or after their text, the characters on both its sides are deleted; an insert
    at either edge of a deleted range, under either placement, never is. Overlap is judged stepwise,
    **each hunk as sent** (r2.2's rule (1) withdrawn): an insertion that comes to
    touch its own change's deletion stays an insertion, and a replacement split by rule 5
    stays a replacement on every piece, so deleting text someone replaced never bounces and a
    split replacement still competes. Only the result is made canonical
    (`rebase::Carried`).
  - **Fully absorbed** (S4): a change whose every deletion is already done and that inserts
    nothing applies nothing: `EditAtBase::hunks` empty, no new version.
  - **Others' insertions survive** (rule 5): a deletion over them is split around them; a
    replacement's text goes at the left end of its range.
  - **Validation first** (rule 7): hunks out of order or range, or off a character
    boundary, **at `base`**: `MPC-E151` (exit 2). Then rights, the rate (`MPC-E901`), the
    backlog, `EditOptions`' version guard and claim policy, as for every edit.
  - A refusal applies nothing.
- **Shared vectors** for the JS client: `crates/base/tests/vectors/live_rebase.json`
  (`[start, end, insert]` hunks; the server's result or conflict, and the mirror's).
- **Parity:** a person's live edit is the typing, typing-over and deleting rows; the agent
  verbs are `insert --at`, `replace --range` and `delete --lines` (same text, same
  attribution), and for an edit made from an older read, `write --base V` (the rewrite row),
  which is merge3 (two inserts at one point
  conflict there, by O5: right for an agent rewriting a doc, wrong for live typing).

## Agent presence (amendment 13)

Agents have no cursor. This gives them, and the people beside them, the same feel as seeing
someone's cursor in a shared doc: who is looking at, has just edited, or is about to edit the
same lines. **Ephemeral awareness, not locking and not history:**
- Nothing here is written to the store, the update log, versions or the engine. It lives in
  the loaded session's memory and is gone when the doc unloads (a test holds the store
  file's bytes unchanged through a session full of reads, claims and notes).
- **Claims coordinate agents; they never block anyone else.** A claim (or a hand-off
  reservation) refuses an edit only when the **host** asks for that on the edit
  (`ClaimPolicy::Respect`), and only an **agent's** (`ParticipantKind::Agent`): a person,
  an app guest or any other kind is never refused or reserved against, whatever the
  policy. The kit never sleeps or waits: a host that holds an agent's edit until a claim
  ends builds that on the events below.
- Visible to whoever can read the doc (the roster's rights).

**Anchored ranges, expanding.** A claim's span (and a view's; not a last edit's, below) is a byte
span carried through every change by `position::transform`: its start with `Bias::Before`
(it sticks to the character before; Yrs `Assoc::Before`), its end with `Bias::After` (the
character after; `Assoc::After`). Text typed at either edge lands inside; deleted text
collapses it to a point; it never inverts (the opposite convention inverts an empty or
near-empty range on the first keystroke at its edge, which a test shows). The kit carries
byte offsets as it does for carets, so the engine stays hidden (no Yrs `StickyIndex`);
the rules are the same.

**Two participants' claims never overlap** (v0.9.2). Claims can come to share an edge: the
text between them is deleted (or one claim's text is, leaving it a point on the other's
edge). Text then typed at that edge joins **one** claim, never both:
- the **typist's own**, if they hold one of the claims meeting there (the first they
  acquired, if several);
- otherwise (a person, a third agent, an outside edit from disk) the claim **acquired
  first** (claim ids are in acquire order), whichever side it is on.

The other claim carries the text outside it (its end stays before the text, its start
moves past it, a point moves to the side away from the claim that took it), and the text
doesn't touch it: no `Edited` end for its owner, no `Respect` refusal for it. One
participant's own claims meeting there (nobody else's) all take it, as before. A
reservation's range keeps plain expanding anchors.

**Last edits, not expanding** (v0.9.1). A participant's last-edit span (the roster's
`last_edit`, `Edited` notes) is about text they wrote, so it is carried the other way: its
start moves past text inserted at or replacing it, its end stays before it. A span that
held text and holds none any more is dropped: what is there now is someone else's (before,
an undo of A's line followed by B typing there gave "A edited" notes about B's line). Its
lines are clamped to the text's lines.

### Claims

`claim(conn, LineRange, ttl_ms: Option<u64>, note: Option<String>, hold: bool) ->
ClaimInfo` needs edit. "I'm working on lines 40–60."
- **TTL:** `None` is `Config::claim_default_ms` (30 s); asks over `claim_max_ms` (10 min) are
  clamped; `Some(0)` is `BadClaim`. The agent picks its own.
- **Overlap at acquire:** another participant's live overlapping claim gives
  `SessionError::Claimed { id, by, name, lines: (first, last), remaining_ms, note }`
  (the claim's lines now), **exit 5** (as `Leased`: someone else holds it for now). Adjacent lines don't overlap. The caller's own
  claims may overlap, except one that others wait for (`ClaimContended`, below).
- **Limits:** `claims_max` (256) per doc, `claims_per_participant` (16): `BadClaim`. A `note`
  over `CLAIM_NOTE_MAX` (1024 bytes, not characters) is `BadClaim` too (`MPC-E304`), on text, on a
  table and on elements, and nothing is taken.
- **Ends**, each one `AuditEvent::ClaimEnded`:
  - `Edited`: by default, when the claimant's (pid's) own change touching it lands (any edit
    path, undo, redo, revert, restore). With `hold`, it survives its owner's edits;
  - `Expired`: on the host's clock, checked in `expire_idle` (so the manager's `tick`) and
    lazily on every claim, roster, activity, read and edit call;
  - `Released`: `release_claim(conn, id: Option<ClaimId>) -> Vec<ClaimId>` (needs read;
    `None`: all the pid's claims here; empty when none was the caller's: the verb exits 1);
  - `Left`: the connection that took it leaves, is kicked, idles out or loses read; and when
    the session closes (unload, delete, release);
  - `Reset`: a store write failed mid-edit and the session reloaded (positions can't be
    trusted then).
  Someone else's edit, a person's included, never ends a claim.
- **"Touching"**: a replacement or deletion that changes a character inside the span, or an
  insertion inside it or at either edge (at an edge shared with another participant's
  claim, only the claim the text joins, above). Deleting only the newline after the last
  line, or text before the first, doesn't touch it.
- `renew_claim(conn, id: Option<ClaimId>, ttl_ms, hold: Option<bool>) -> ClaimInfo` (needs
  edit; `None` id: the caller's only claim here, else `NoClaim(None)` / `BadClaim`): expiry
  becomes `now + ttl`, and `hold` is set or cleared. Someone else's claim: `BadClaim`.
- `claims(conn) -> Vec<ClaimInfo>` (needs read): every live claim, oldest first.
  `claim_remaining_ms(conn, id) -> u64`: `expires_ms - now_ms` on the host's clock,
  deterministic; `NoClaim(Some(id))` (exit 4) once it ended.
- `ClaimInfo { id, pid, name, conn, lines, start, end, taken_ms, expires_ms, remaining_ms,
  note, hold, for_edit, waiters }`: where it is **now**, in lines and bytes. `ClaimId`
  displays as `claim-12`; `ClaimId::parse` reads that or `12`.
- A connection that holds or waits for a live claim **doesn't idle out** (bounded by the
  claim's TTL), so a one-shot CLI connection keeps its claim.
- **Claim events** (K2's ask; wire 3). The roster's
  `ClaimStarted`, `ClaimStartedElems` and `ClaimEnded` carry `actor: ClaimActor { name, kind,
  colour }` (the claimant's when they took it; their id is `who`) and times: `started_ms` on a
  start, `at_ms` and `at_rev` on an end. `at_rev` is the change that ended it
  (`Edited`, `Deleted`), else `None`.
- **An agent's claim on elements moves its presence** (`claim_elems`; K2's ask): its
  selection is **replaced** by the claimed keys (in the order given), and its focus goes to the
  claim's first container in document order (each key's, through the view schema, else
  `Pack::container_of`; the earliest by
  its position in its list). For a deck: a claim on shapes focuses their slide, a claim on
  slides 259 and 258 (positions 4 and 3) focuses 258. A person's claim leaves their presence
  alone. Later calls override both; the roster carries them at the next flush, after the
  claim's start.

**Waiters and anti-starvation.** `register_waiter(conn, id) -> Waiting { claim, position }`
(needs edit) puts the connection in the claim's FIFO queue (again: a no-op reporting the
place; the caller's own pid's claim, or a full queue of `claim_waiters_max` (64): `BadClaim`).
`cancel_waiter(conn, id) -> bool` (needs read). A waiter that leaves the doc leaves the
queue. **While another participant waits, the owner can't extend the claim** (a later
expiry) **or give it `hold`**, through `renew_claim` or a new overlapping claim of its own:
`SessionError::ClaimContended { id, waiters, remaining_ms }`, exit 2, nothing changes. A
shorter TTL or clearing `hold` is allowed. The claim still ends normally.

**Hand-off reservations.** When a claim with waiters ends (any way but `Reset` or the
session closing), its range (anchored, as the claim's was) is **reserved for the first
waiter still present** for `Config::claim_handoff_ms` (2 s, from `Host::now_ms`; 0 turns
this off), so the owner can't grab it back before the waiter acts.
- During it, an **agent's** new overlapping claim, or an agent's `Respect` edit touching it,
  by anyone but the reserved waiter is refused with `Claimed { id: <the ended claim>, by:
  <the waiter>, remaining_ms: <the reservation's remainder>, note: None }`. Anyone else (a
  person, an app guest) is never affected; `Ignore` edits never are.
- The reserved waiter **uses it** with its first edit touching the range (any policy; it
  then passes on) or its first claim overlapping it (the rest of the queue moves, in order,
  onto that new claim as its waiters).
- It **lapses** at its deadline (checked as claims expire), or ends when the waiter
  `cancel_waiter`s or leaves. Except when used by a claim, it then **passes to the next
  waiter** still present, FIFO, with a fresh deadline.
- Events: `AuditEvent::Reserved { key, claim, pid, conn, lines, until_ms, waiters }` at each
  grant (wake `conn`), `ReservationEnded { key, claim, pid, how: ReservationEnd, lines,
  version, next_waiter }` (`Edited`, `Claimed`, `Lapsed`, `Cancelled`, `Left`, `Reset`;
  `lines` and `version` as in `ClaimEnded`, below).
- `reservations(conn) -> Vec<ReservationInfo { claim, pid, name, conn, lines, start, end,
  until_ms, remaining_ms, waiters }>` (needs read). A reserved or queued connection doesn't
  idle out. A late agent can't join a reservation's queue (`register_waiter` names live
  claims only): it retries after `remaining_ms`.

**Events** (metadata only; the claim's note is not in them):
- `AuditEvent::ClaimTaken { key, claim, pid, conn, lines, expires_ms, hold, for_edit }`;
- `AuditEvent::ClaimEnded { key, claim, pid, how: ClaimEnd, lines: LineRange, version: Seq,
  next_waiter: Option<(ConnId, String)>, waiters: Vec<(ConnId, String)> }`, waiters first
  in line first. A host waiting for a claim wakes its waiters from this, in order, and never
  polls. Like every event it comes with the session locked: queue the wake-up; don't call
  back into the kit from it. The range is then reserved for `next_waiter` (above): wake it
  on `Reserved`.
- **`lines` and `version` as it ends** (amendment 14), on `ClaimEnded` and
  `ReservationEnded`: `lines` is the range's current lines (1-based, inclusive), after the
  edits made while it was live moved its anchors; `version` is the doc's version at that
  moment (after the edit that ended it, for `Edited`). It is the same number reads report
  (`ReadResult::version`, `ToolOutput::version`, the fence's) and `--if-version` compares,
  so a host can tell a bounced agent "lines X–Y are free; the doc is at `version`; re-read",
  and the agent's next edit guarded by the version it last read is refused with `doc
  changed since V (now W)` (W: this `version`, if nothing landed since). For `Reset` (a
  reload after a failed write), both are the reloaded doc's (lines clamped to its text).

### The claim policy on edits

`ClaimPolicy::{Ignore, Respect}` (default `Ignore`), chosen by the host per edit:
`edit_with_policy(conn, root, policy, f)`, `edit_with_options(conn, root,
&EditOptions::new().policy(p), f)` (with `if_version` too), `replace_text_with(.., policy)`,
`write_base_with(.., policy) -> WriteReport`, and `run_tool_with(conn, root, argv, stdin,
&ToolOptions::new().policy(p))`. The old calls (`edit_with`, `replace_text`, `write_base`,
`run_tool`) are these with `Ignore`: behaviour unchanged. `edit`, undo, redo, revert and
restore always ignore claims.
- `Ignore`: claims refuse nothing (notes still say who is there).
- `Respect`: an **agent's** edit that touches another participant's live claim, or a
  reservation held for someone else, is refused with `Claimed` (exit 5) and nothing
  applies. **Only `ParticipantKind::Agent` is ever refused**: a person, an app guest or any
  other kind never is. Only the policy changes the outcome: with `Ignore`, the same edit
  applies.
- A host's auto-wait (an agent waits up to the claim's remaining time, FIFO, then edits) is
  `Respect` + `register_waiter` + `Reserved` (or `ClaimEnded`), in the host.
- The claim at acquire is separate from the policy: a new claim overlapping another
  participant's live claim is refused (`Claimed`) for every kind. A refused claim never
  stops anyone editing.

### `--for-edit` on read verbs

`cat`, `head`, `tail`, `view`, `grep` and `sed` (without `-i`) take `--for-edit [--ttl
MS]`: the read also takes a short implicit claim on the lines it showed
(`Config::for_edit_ms`, 30 s, unless `--ttl`: milliseconds, or `Nms`, `Ns`, `Nm`). `cat`
claims the whole doc, `grep` the span from its first to its last selected line, the others
their lines. The claimant's next edit touching it ends it (`Edited`). `ToolOutput::for_edit:
Option<Box<ForEdit>>` (boxed: rare and large):
- `Claimed(ClaimInfo)`;
- `Conflict(ClaimInfo)`: another participant's live claim overlaps; **the read succeeds**
  unchanged and nothing is taken;
- `NotTaken(SessionError)`: no lines shown (`head -c`, a script that isn't `a,bp`), no edit
  right (`Forbidden`), or a claim refusal (`BadClaim`, `ClaimContended`).
`Display` is one `note: for-edit: …` line for stderr. `--ttl` without `--for-edit`,
`--for-edit` with `sed -i`, and `--for-edit` on `wc` or `diff` are usage errors (exit 2).

### Heads-up notes

Every read and edit through `run_tool` returns `ToolOutput::notes: Notes` about the lines it
touched (a read: the lines shown, `cat` the whole doc, `grep` its selected span; an edit:
the lines it changed). A note is another participant's:
- live **claim** (`Claimed`, with its note and time left);
- a **person's** caret (`Caret`) or selection (`Selection`);
- **recent edit** (`Edited`: their latest change, within `note_edit_window_ms`, 60 s);
- **view** (`Viewing`).
The caller's own presence never makes a note. `Note { pid, name, kind, participant_kind,
lines, age_ms, claim, claim_note, remaining_ms }`, ordered claims, selections, carets,
edits, views, then newest first.
- **Deduped** per (reader pid, other pid, kind, lines) within `note_repeat_ms` (60 s).
- **Rate-limited** per (reader pid, doc): at most one non-empty batch per
  `note_interval_ms` (5 s), of at most `note_batch_max` (5); the rest of a batch is
  `more` (`note: +N more`). Notes the interval holds back are counted in `held`, aren't
  marked as given, and come in a later batch if they still apply. A 20-read loop over a
  busy doc prints a handful of lines, not a wall.
- **Rendering:** `Display` for `Note` is **one line starting `note: `** (control characters
  escaped), e.g. `note: Agent B (agent-b) claimed lines 40–60 "rewriting intro" (12 s ago,
  18 s left)`, `note: Sam (sam) viewing lines 40–62 (8 s ago)`, `note: Ana (ana) has a caret
  at line 45 (3 s ago)`. `Notes` displays one such line per note, then `note: +N more`;
  nothing for an empty batch. **For stderr only: `stdout` never changes** (a test compares
  it byte for byte with and without others present).
- **JSON** (`--presence json`): the kit has no serde. `Note`, `ClaimInfo` and
  `ActivityEntry` list their fields in a stable order for the host to serialise; enums as
  `NoteKind::as_str` (`claimed`, `selection`, `caret`, `edited`, `viewing`, `overwritten`),
  `ClaimEnd::as_str`, `ActivityKind::as_str`.

### When an outside save removes someone's text

A save from a stale buffer holds older text plus the saver's change, so the merge reads it as the
file deleting what others wrote since (an editor, or an agent using its own file tools). The merge
stays as it is: the save is taken in. Since v0.9.7.2 the person who wrote that text is told what
may have gone, and the note carries it.

**Who.** **Authors who wrote through the kit**, by provenance: each character's own author on the
merge's whole lines, plus the person an assistant acted for (only the text made on their behalf).
Whoever put text back by an undo or revert is told where, without the text. **Text from a file save
has no author to tell** (`kit:external`), so two file-tool agents overwriting each other get no
note: an audit row names `kit:external`.

**Which.** A line the merge takes where the trimmed change takes something other than whitespace,
written since the last outside save, or within `outside_note_window_ms` (24 h; 0: only since the
last save). The second covers an old buffer saved after a fresher one. A removal the kit can't tell
from a move, or from the author deleting their own line in another program, is reported too: every
sentence says "may have".

**What it says.** One note per save per person: `Note { kind: Overwritten, overwrite: Some(..) }`,
`Overwrite` carrying `yours` (their own characters, exact, at most 16 KiB a note), `file`, `region`,
`change`, `not_shown`, `version` (the version holding it, **only if this reader has the history
right**) and `restore_from` (the same version, to tell someone who does). The exact strings:

```text
An outside save may have removed your text (L2). Version 41 holds it. Copy it back from there: restoring that version replaces the outside save's change and everything since. It read "the agent's line\n".
An outside save may have replaced your text (L2). Version 41 holds it. Copy it back from there: restoring that version replaces the outside save's change and everything since. It read "alpha beta\n"; the file now has "alpha gamma".
An outside save may have removed your text (L2). Someone with history access can restore it from version 41. It read "sam's line\n".
... N more characters not shown; version 41 has them.
... N more characters not shown; someone with history access can restore it from version 41.
An outside save may have removed your text (L2). The text is no longer held here. Version 41 holds it. Copy it back from there: restoring that version replaces the outside save's change and everything since.
An outside save may have removed your text (L2). The text is no longer held here. Someone with history access can restore it from version 41.
An outside save may have removed your text (L2). The text is no longer held here. See change 8 in the log.
An outside save may have removed or replaced your text in 7 more places. See change 90 in the log. Version 41 holds the latest of it.
```

Text in the line is escaped (`\n`, `\"`, `\\`), so an agent reading stderr can paste it back
exactly. **The way back is copying:** no single call restores the text and keeps the saver's
change, and `restore` of the version replaces it.

**Delivery.** `RosterEvent::Overwritten { to, overwrite }` to the author's own subscriptions
(`Snapshot.overwritten` for a late one); the next verb that returns `Notes`, whatever its lines,
the interval or the batch size; `Session::take_notes(conn)`. A push doesn't consume a note. No read
right: nothing, not even a count, until they can read again. `AuditEvent::OutsideOverride { key,
change, rule, region, by, version }` has line numbers only. `AuditEvent::NotesWithoutChange { key,
change, version, authors }` says notes were planned for a commit that changed nothing: not expected, as
an override is a real write. The notes wait in memory until the doc unloads and nothing about them is
stored; report it as a kit bug.

**Bounds.** 16 KiB of text a note (`OVERWRITE_TEXT_MAX`); 32 places (`OVERWRITE_CELLS_MAX`), the rest
counted; 64 waiting notes per person per doc (`OVERWRITE_PENDING_MAX`), then a roll-up with no text;
1 MiB of text per doc (`OVERWRITE_DOC_TEXT_MAX`), oldest first; `outside_note_text_keep_ms` (24 h).
Past the last two the note keeps the fact and says the text is no longer held. A purge takes the
text and the version from every waiting note; erasing a participant takes their notes.

**Where they live.** In memory. An unload hands them, text included, to the manager for the doc's
next session (at most 64 MiB of text, 1,024 docs; a doc dropped past that is an audit row,
`notes_dropped`). **A restart loses them**; the version, the log and the audit row remain.

**Known limits (v0.9.7.2).** Text past 32 places isn't carried. Roll-ups carry no text. Typing in
flight at the start of a removed line lands on the next line with no signal. Notes are lost on a
daemon restart. File-tool text has no author to tell.

**`write --base` conflicts.** `write_base_with` returns `WriteReport { outcome,
conflict_notes: Vec<(usize, Note)>, notes }`. For `WriteOutcome::Conflicts`, each
conflicting region (carried from the base onto the live text) names who has claimed it and
who last edited it (`Claimed` / `Edited` notes, whatever the edit's age): "lines 40–60
claimed by agent-b, 12 s ago". **Only participants still present are named**: an editor
whose connections have all left (a one-shot CLI call that idled out) is not; the change
itself is in `log` and `blame`. These are the conflict's own
report: not deduped or rate-limited. An applied write carries heads-up `notes`.

### Activity

`activity(conn, n) -> Vec<ActivityEntry>` (needs read, as the roster): the last `n` rows of
a per-doc ring of `activity_max` (256) rows, oldest first. `ActivityEntry { pid, name, kind,
verb, lines, at_ms, claim }`, `kind`: `Read` (a `run_tool` read verb), `Edit` (every change:
`verb` is the tool's form, `sed -i`, or the call's kind, `edit`, `write --base`, `undo`,
`restore`...), `Claim` (taken or renewed: `claim`, `claim --renew`, or the read verb for
`--for-edit`), `ClaimEnded(ClaimEnd)`. Line numbers are as they were then (a log, not
anchors). Memory only: dropped when the doc unloads; a participant erasure drops that pid's
rows (and its note dedupe entries).

## Disk sync

For a session opened with `open_file`, **the file on disk stays true**: the doc is written
back to it, and edits made to it by other programs are merged in. The kit does the file I/O
(std only) but never watches: the host's watcher calls `file_changed()`, and `tick()` runs a
cheap stat backup. The three edit paths above are unchanged; disk sync sits beside them.

**Opening.** The host resolves and jails `path`. The kit checks again: `root` must be a
folder, and `path` must be a regular file (not a folder, device or pipe) **inside `root`, with
no link at any component below it** (see "Paths under the root"). Otherwise `BadPath`.
- A new doc is imported from the file (it must exist; `Declined` as for `open`).
- A stored doc is **reconciled**: if the file isn't what the doc last synced (`synced_hash`:
  HMAC-SHA256 under the doc's own key, never a plain content hash),
  the difference is merged in as an outside edit (an edit made while no session was loaded),
  and changes the file never got (a process that stopped before write-back) are written by the
  next write-back. A file that is gone opens `Missing`.
- Opening and closing an untouched file **never writes it** (bytes and mtime unchanged).

**Write-back (doc → file).** Any change marks the session dirty. It is written when the doc
has been quiet `write_quiet_ms` (1 s), or `write_max_delay_ms` (5 s) after the first unwritten
change, on `flush(conn)`, on unload, and on `release()`. Each write:
1. checks the file first: an outside edit is merged in before anything is written, so the
   kit never overwrites content it hasn't seen (the window left is an edit made in the file
   itself between that read and the rename; a delete in it is caught, and a rename-save too on
   Unix: step 3);
2. renders with `pack.encode` (BOM and line endings restored) and skips if the bytes equal
   what the file holds. A skipped write still brings the **disk replica** (the doc as the
   file holds it, below) up to the doc when the doc changed since the replica was synced: a
   change that moved no byte (an edit and its undo, a delete and a retype, a restore or
   revert to the file's text) puts the same text back on new elements (v0.9.4). Since
   v0.9.5 an outside edit uses only the replica's text, so this keeps the replica exact for
   the sync check, not for correctness. The marker is the doc's change counter (v0.9.5; O(1)): the
   replica was synced at version `synced_seq`, stored with it, and any change moves the
   version past it, a delete-only one included (v0.9.4's state vectors missed those). A
   re-sync is one full encode, stored as the synced state. A grid change that re-identifies
   elements re-syncs too, after its store commit; if that fails the change stands (`Ok`, on
   the undo stack), the failure is an `AuditEvent::DiskError`, and an outside save or a
   write-back re-syncs first;
3. is **atomic**: a temp file beside it (`.<name>.~mp<pid>-<n>.tmp`; `is_write_temp(name)`
   tells a watcher to ignore it), the old file's permissions, fsync, put in the file's place,
   fsync the folder, all through the folder's handle (the temp file is created in it and put
   in place within it). A link at the file's place, or on the way to it, is never written
   through: nothing is written and the state is `Missing`. Temp files an interrupted write left
   are removed on open;
   - a write-back **never makes the file** (v0.28.4). The temp file is **swapped** with the
     file in one step that fails when the file isn't there (Linux `renameat2` with
     `RENAME_EXCHANGE`, macOS `renameatx_np` with `RENAME_SWAP`, both within the folder's
     handle; Windows `ReplaceFileW`, with the folder's id checked before and after it, as it
     takes paths). The file swapped out is then checked to be the one the write-back read in
     step 1 (its device and inode; on Windows, where a stat has neither, the volume and file id
     of the file the write-back's own look found just before it wrote the temp file). So a file
     deleted at any moment of the write-back stays deleted (as one deleted before it: below),
     and a file another program put in its place (a rename-save) is put back and left as it
     is: nothing is written, the write in flight is cleared, and the next write-back takes
     that file in as an outside save first;
   - **the gap left:** a file system that can't swap (`EINVAL`, `ENOTSUP`, `ENOSYS`; on
     Windows one without `ReplaceFileW`), and every other Unix, gets the file looked at again
     just before a plain rename: a delete or a replacement **between that look and the
     rename** still goes unseen (the delete brings the file back, the replacement is written
     over). The kit's rows run both ways on Linux and macOS (the swap, and the look again
     forced); the Windows path is built, never run, by the kit's checks;
   - a write meant to create a file (a conflict copy) renames as before, making the file when
     nothing is there. The two are told apart by the caller, never guessed;
4. records the new synced hash (keyed), position and state. The record is written **before**
   the rename and promoted after it, so a crash in between is recognised on the next open
   (the file matches the write in flight) instead of looking like an outside edit;
5. remembers the last 8 written hashes for **echo suppression**: keyed, in memory only, each
   for `own_write_ttl_ms` (60 s), and forgotten by a purge and by every outside save taken
   in (v0.9.5).

If the file was deleted, replaced by a folder, or a link was put at its place or on the way
to it, nothing is written: the state is `Missing`, the doc and its edits are kept,
`AuditEvent::FileMissing { unflushed }` is emitted, and the host decides the grace period.
When the file comes back, it is checked like any outside edit. A write-back that finds the
file gone part-way (at its own look or at the swap, step 3) reports exactly this, the same as
one that found it gone before it started: the same flush outcome, events and status, no write
in flight, the doc and its history kept.

**Paths under the root.** Files under a document root are opened without following links.
Every file or folder the kit opens, reads, stats, writes, renames, removes or lists under a
root (the first read, every reconcile, outside saves, write-backs and their temp files,
conflict copies, tier-0 files) is reached component by component from the root's handle, and
a link at any component of the path below the root (a symlink; on Windows any reparse point,
junctions included)
is refused, never followed, whether it points inside the root or out of it. What is read,
stat'ed or written goes through the handle opened, so a folder swapped for a link between a
check of the path and its use can't redirect a read or a write. At open the refusal is
`BadPath` (`MPC-E411`), with nothing read; an open session that finds a link on its path
treats the file as gone (`Missing`). The hard-link refusal (`Declined` `hard_linked`,
`MPC-E412`) is checked on the opened handle's own count of names, on Unix (on Windows the count
isn't read, so a hard-linked file isn't refused there).
- Linux: a walk that opens each folder with `O_DIRECTORY | O_NOFOLLOW` from its parent's
  handle. The faster `openat2` is not used: the machines that run the kit's tests refuse it, and
  one tested path is kept over an untested faster one.
- macOS: `O_NOFOLLOW_ANY` (macOS 11 on); before it, the same walk.
- Windows: a walk that opens each component with `FILE_FLAG_OPEN_REPARSE_POINT`, refuses a
  reparse point, and holds each folder open without delete sharing for the whole call. The
  kit's tests don't run this walk (its rows run on Unix).
- The root itself is the host's; a link above it is the host's business. A host may name the
  file through a link above the root (`/var/…` for a root resolved to `/private/var/…`); the
  kit never resolves a link below it. A path with `..` is refused.
- Only the path from the root to the file is checked: links elsewhere in the root (a host's
  own, such as instruction files linked into a hidden folder) refuse nothing. A change met
  inside a call (a folder on the path swapped and back while it is opened, a folder put at
  the file's place before a rename or a removal) is the same refusal as a link standing there.
- A conflict-copy folder the host keeps under the root is made and used beneath the root too;
  one it keeps outside the root is its own (made as given; only the copy's name is opened in
  it).

**Outside edits (file → doc).** On `file_changed()`, or when `check_disk()` / `tick()` finds
the size, mtime or inode changed (a rename-save changes the inode):
- the file holds the last synced content → nothing;
- it holds an older write of the kit's from the last 60 s, made **since the last outside
  save** (an echo, or an editor saving a stale buffer) → not an edit (`OwnWrite`), reported
  once as `AuditEvent::EchoSuppressed`; the next write-back puts the doc back. An older one,
  one from before a purge, or one from before an outside save that was taken in, is an
  outside edit (v0.9.5: before, a person who saved, then saved again the bytes of an earlier
  kit write, an undo for instance, had that save discarded and overwritten);
- otherwise: a version "before external edit" is cut (when the doc moved since the last
  version), the save is merged into the live doc as the reserved participant `kit:external`
  (`EXTERNAL_PID`, its own client ID per doc, `via: "disk"`, no `on_behalf_of`), and a
  version "external edit" is cut, all in one store transaction. Subscribers get a
  `ChangeEvent` from `kit:external`; the host gets `AuditEvent::ExternalEdit { seq }`.
- **The merge (v0.9.5)** is three-way, onto the live doc: base = the **last synced text**
  (what the file held), ours = the file's new text, theirs = the **live text**, dirty or
  not (`text::merge::merge3_keep_both`). Both sides are diffed from the base with pure line
  insertions slid to line starts and pure line deletions to whole lines (`outside_sides`).
  Its hunks are on the live text and are
  applied to the live doc as they are, so edits typed since the last write-back are kept,
  and the next write-back writes the merged result.
  - **Clean** (no overlap): `write --base`'s merge and pair rules (O1–O5): the save lands
    exactly as the plain editor made it.
  - **Overlap** with a change not yet written back: **both are kept**, as the CRDT merge
    of v0.1.0–v0.9.4 kept them, at **line granularity**: each hunk that meets an overlap is
    widened to whole lines (`outside_merge_sides`), then every line either side deleted is
    gone and every line either side wrote lands whole. At one point, pure insertions go
    before replacements, and the live side first within each. A change made identically
    on both sides is taken once. It makes no conflict copy (those are tier 0's), and the
    save is never refused: only the pack can turn the merge down (below). Two sides' lines
    are never spliced into one (a text diff of a multi-line change, merged at the
    character, could: `p12:63ed:95`).
  - **Where both were kept** (`ChangeEvent::kept_pairs`; `text::merge::merge3_keep_both_kept`):
    one `KeptPair` per overlap region in which both sides' written lines are in the result,
    in order, each with `live` and `file`: the first and last line (1-based, inclusive) of
    that side's lines in the root's text after the save. Empty for every other change, for a
    clean save, for a region where one side only deleted (nothing of it is kept), and for a
    save the pack took whole. **What the merged text holds there:** only the two sides' own
    lines: no marker, separator or blank line is added, and every kept line is one side
    wrote, whole. **Their order is the merge's rule, not "live first":** at one point the
    live side's lines come first, but each side's text lands where its own change starts, so
    when the file replaced lines inside which the live side inserted a line, the file's lines
    come first; and when the live side wrote both before and after the file's lines, its
    range encloses the file's. **A host uses the ranges** (to mark, compare or pick a side),
    never an order of its own.
  - **A merge the pack refuses** (`Pack::check_merged`): some formats' lines depend on each
    other (JSON's commas and brackets), so two valid texts can merge, clean or kept-both, into
    one that isn't. A pack can check a merged text; the kit asks it of every outside save's
    merge and every clean `write --base` merge of a text doc, and acts only when the merge
    fails the check and both merged texts (the file's new text and the live text; for `write
    --base`, the writer's text and the live text) pass it. A text that already failed is the
    writer's own, and is merged as before. On a refusal:
    - **outside save:** the save is **taken whole**, as a merge onto the live text with no
      change of its own (`merge3_keep_both(live, file, live)`), so the file and the doc hold
      what the person saved. The live text it replaces is in the "before external edit"
      version (cut whenever the doc moved since the last version, as for any outside edit),
      and the removal notes ("When an outside save removes someone's text") tell each author
      what went and which version holds it. Nothing is lost, and the file stays valid.
    - **`write --base`:** a conflict (`WriteOutcome::Conflicts`, exit 1), nothing applied:
      one region over every line either side changed since the base
      (`text::merge::refused_merge`). The writer re-reads and writes again.

    The default check passes every text, so a pack that doesn't implement it merges as
    before. Structured docs and tier 0 don't ask it.
  - Before v0.9.5 the save was made on the **disk replica** (the doc as the file held it)
    and the CRDT update merged in. A change that moved no byte puts the text back on new
    elements, so a replica synced before it held the old ones. The save's deletes then
    missed and its inserts landed beside the copy (`LINE three3`). v0.9.4 re-synced the
    replica whenever the doc rendered the synced bytes. That left the write delay open: a
    change that moved no byte, then an edit not yet written back. Now only the replica's
    **text** is used, as the base.
  - The replica then takes the file's text. When the doc holds the file's text, the
    replica becomes the doc (same elements). Otherwise the save is made on the replica as a
    client of its own, one the doc never holds. The doc can't render the synced bytes
    again without a change or a write-back, and either replaces the replica whole. Nothing
    is ever merged from the replica into the doc.
  - Since v0.24 a text doc's session owns its texts on Yrs: edits are planned on them and the
    engine adapter keeps no copy of its own (its reads walk the doc). The canary compares the
    session's text with a fresh read on its sample; on a mismatch the edit is refused, typed
    (`DocError::Apply`, nothing applied), it is reported, and the session takes the doc's texts
    back. A structured doc keeps the engine's cache.
  - Since v0.24 the session's texts, the disk replica's and the read bases' share one copy
    until the live text changes: a write-back, an outside save the doc then holds and a read
    base take the live text without copying it. An edit gives the live text a new copy and
    leaves the replica's and the read bases' as they were taken.
  - Since v0.24 a text doc's replica holds the file's **texts only** in memory, on Yrs as on
    the native engine. On Yrs the synced state the store keeps is unchanged: the same rows and
    bytes. The one step that needs the replica's elements, a save the doc doesn't hold made
    as a client of its own, decodes that stored state on demand. So do the sync check's
    element comparison and a purge's re-encode. The decode is checked first: the stored
    state must be the one the session synced (its length) and hold the replica's texts.
    Otherwise the save is refused with `DocError::Load`, and nothing is merged or stored.
    A structured doc's replica stays a decoded doc: its outside edits align on the replica's
    keyed state.
- A file that is the same text in other bytes (CRLF ↔ LF, a BOM added) adopts the new format.

The disk is never the merge authority: the session is never replaced with the file's content
wholesale, and no CRDT metadata is ever written into the file.

**Declined.** A file that stops decoding (binary, not UTF-8, too large, mixed line endings) is
never written. The doc is marked `declined` (stored), edits are refused with `Declined`, and
`AuditEvent::FileDeclined { code }` is emitted for the host to tell participants. When the file
decodes again it is merged in and the doc is live again (`FileRestored`).

**Renames.** A rename the host paired: `SessionManager::rekey(old, new)` for the key and
`Session::file_moved(new_path)` for the file (re-checked like `open_file`). An unpaired rename
is a delete (`Missing`) plus a new file.

**Line-aligned edits.** A minimal diff can express "add a line" as an insertion that starts
mid-line (`"7\nagent-1"` after `agent-1`). As a CRDT change, a concurrent line added at the
same spot would then land inside it. So the edit paths that diff (`edit_with`,
`replace_text`, outside edits) slide pure line insertions to line starts
(`text::lines::align_insertions`; same resulting text). `edit` takes hunks as given.

| Call | What it does |
|---|---|
| `SessionManager::open_file(pack, &key, path, root)` | open, import or reconcile, as above |
| `SessionManager::tick()` | idle expiry, stat backup (every `disk_poll_ms` while anyone is present; also on join), due write-backs, idle unload |
| `SessionManager::poll_disk()` | the stat check on every loaded file now |
| `Session::file_changed()` | the host's watcher saw a change: read and merge |
| `Session::check_disk()` | read only if size, mtime or inode changed |
| `Session::file_moved(new_path)` | the file now lives at `new_path` |
| `Session::flush(conn)` | needs read; `FlushOutcome { written, hash (HMAC-SHA256 hex of the doc's bytes under the doc's key: compare only with this doc's hashes; a purge changes it), disk }` |
| `Session::file_path()` | the path as given |
| `Session::audit_disk_sync()` | The sync check (v0.9.4): when the doc is `Clean`, the disk replica must hold the doc's text on the doc's elements; returns `SyncDrift::Text { root }` / `Elements { root }` for each root that doesn't (metadata only), empty otherwise. A structured doc's replica must hold the doc's keyed state (keys, values, places), root by root (`Elements { root }`); its outside edits align on the replica after the same re-sync. In any disk state (v0.9.5), `SyncDrift::Pending { replica }` when the doc or the replica holds an update it couldn't integrate (missing dependencies) or is poisoned. Read-only, O(doc) (a blame of each root on both): for a nightly audit or a test, not the edit path |

`DiskState`: `Clean`, `Dirty { since_ms }`, `Missing`, `Declined(reason)`. `DiskCheck`:
`Unchanged`, `OwnWrite`, `Ingested { version }`, `Missing`, `Declined(Declined)`.

Host duties: watch the file's folder (editors save by rename) and call `file_changed()`, with
a short debounce, since a watcher may fire mid-write and the kit merges what it reads; ignore
`is_write_temp` names; key sessions by file identity; decide the grace after `Missing`.

## Tools

`Session::run_tool(conn, root, argv, stdin) -> Result<ToolOutput, ToolRunError>` runs one
command-line verb on a live doc (`k2_mpc_base::tools`). `argv[0]` is the verb; the
host strips the doc path and passes the rest as given. The verbs are pure functions over
text (no I/O, no programs run, linear-time regexes with size limits, output at most
`tools::MAX_OUTPUT_BYTES`); every text pack reuses them.

| Verb | Kind | Supported (GNU semantics for this subset) |
|---|---|---|
| `cat` | read | `-n -b` |
| `head` | read | `-n [-]N`, `-c [-]N`, `-NUM` (GNU size suffixes) |
| `tail` | read | `-n N`, `-n +N`, `-c [+]N`, `-NUM` (`-f` is the host's `watch`) |
| (read verbs) | read | `cat`, `head`, `tail`, `view`, `grep`, `sed` without `-i`: `--for-edit [--ttl MS]` ([amendment 13](#--for-edit-on-read-verbs)) |
| `wc` | read | `-l -w -c -m` (prints the doc name, as `wc FILE`) |
| `grep` | read | `-E -F -G -e -i -y -v -w -x -c -o -q -s -l -L -H -h -n -m N -A/-B/-C N -NUM --color=never` |
| `sed` | read | as `sed -i` below, printing the result |
| `diff` | read | `-u -U N --unified[=N] --label L` (twice); the old text on stdin; exit 1 when different |
| `view` | read | `--lines a,b` (`$` allowed) |
| `sed -i` | edit | `s///` (`g N i I p`, `& \0-\9 \n \t`), `d p a i c y = q`, `#` comments; addresses `N $ /re/ \cREc` (`I`), `a,b`, `a,+N`, `!`; `-n -e -E -r -s --sandbox`; GNU `-i` and BSD `-i ''` |
| `patch` / `apply` | edit | one file's unified diff on stdin; `-p N -R --dry-run (--check) -F N --partial -s` |
| `append` | edit | stdin's text; `--ensure-newline` |
| `insert` | edit | `--line N`, `--after N` (whole lines, like `sed 'Ni\'`/`'Na\'`), `--at L:C` (as is) |
| `replace` | edit | `--lines a,b` (like `sed 'a,bc\'`), `--range L:C-L:C` (half-open, as is); or `--old TEXT --new TEXT [--all]` (exact text, below) |
| `delete` | edit | `--lines a,b` (like `sed 'a,bd'`), `--range L:C-L:C` |
| (edit verbs) | edit | every edit verb above, and every pack verb: `--if-version V` ([below](#--if-version-on-edit-verbs-amendment-14)) |

- **Read verbs** need read. They read as `read` does, in the same lock: a **read base** is
  recorded (so `write_base(V)` works from the version printed), "contributors since last
  read" moves on, and line-ranged reads (`head -n`, `tail -n`, `view`, `sed -n 'a,bp'`)
  set the connection's **viewing range**. `ToolOutput.fence` carries the fence.
- **Edit verbs** need edit and run inside `edit_with`: the tool computes on the live text
  and the result applies as **one change** (or nothing does). The caret ends at the last
  hunk; one `undo` reverts one verb. `patch --dry-run` is an edit verb that never applies
  (it still needs edit and takes a rate-limit token).
- **Bytes and text.** Byte tools (`cat` without flags, `wc`, `head -c`, `tail -c`) see the
  file's exact bytes (`pack.encode`: BOM and CRLF restored). Line tools and edit verbs see
  the doc text (`\n`, no BOM); edits are encoded back by the pack, so a CRLF file stays CRLF.
- **Refused, nothing applied** (exit 2): unsupported flags or commands
  (`ToolError::Unsupported { flag, hint }`); `sed` `e w r R W` and the `s` flags `e w`, backup
  suffixes (`-i.bak`, `-i .bak`, `-in`, `--in-place=SUF`: versions replace backups) and
  backreferences in a pattern (`ToolError::Refused`); malformed input (`Usage`); bounds
  (`Limit`). A pattern or script is compiled before the doc is touched.
- **Patches are all or nothing** by default: a failing hunk applies nothing, exit 1, and the
  report shows each failing hunk with the live lines where it was expected. `--partial`
  applies what fits and prints the rejects. Hunks are located as GNU patch does (offsets,
  fuzz up to `-F` (2), start/end anchoring for one-sided context).
- **Exact replace** (`replace --old TEXT --new TEXT [--all]`, the find-and-replace row): the
  agent's "replace this text with that", with no regex or escaping.
  - **Exact.** `--old` is matched byte for byte (case, whitespace, line breaks) on the doc
    text the other edit verbs see: `\n` line breaks, no BOM. A CRLF file's `\r\n` and its BOM
    are restored when it is written, so `--old` with `\r\n` doesn't match (the report says
    so, below).
  - **Unique unless `--all`.** Matches are counted left to right without overlaps (what
    `--all` replaces, like `str::replace`). Exactly one applies; when the only one overlaps
    another occurrence of `--old` (`aa` in `aaa`), that counts as more than one. With
    `--all`, every match is replaced.
  - **Refused, nothing applied, exit 1**, with a report on `stdout`:
    - **More than one match:** the count, and each match's line or lines (`1, 3–4, 7 (×2)`,
      in the text before the edit). The first 20 are listed, then "and N more". The report
      says to add surrounding text to `--old`, or to pass `--all`.
    - **No match:** says so, with hints that never apply anything: `--old` has `\r` (and
      whether it matches with `\n`), it starts with a BOM, or it would match with
      whitespace loosened (runs as one space, ends trimmed), case ignored, or both (count
      and lines). With no hint, it says how to copy the text exactly.
    - The report never quotes the doc's text (it is not fenced): use `view --lines a,b`.
  - **`--old` must be non-empty; `--new` may be empty** (deletes the match). Both are
    required. Each is given once. `--old`/`--new` exclude `--lines`/`--range`. Any of
    these is exit 2 (`ToolError::Usage`), as is stdin that isn't UTF-8 when read.
  - **`-` reads one of them from stdin** (not both; `--old -` with stdin `-` matches a
    literal `-`). Without `-`, stdin is not read. Values may start with `-`
    (`--old --lines`, `--old=-x`), since `--old`/`--new` always take the next argument.
  - **Success:** exit 0, one change, attributed and undone like any edit verb. `stdout` is
    empty, except `--all`, which prints `replaced N matches in notes.md (at lines …
    before the edit)`. `--old` equal to `--new` succeeds as a no-op: no new version,
    `no change to …`.
  - The match is found in the **live** text inside `edit_with`, so an edit by someone else
    since the agent's read moves the match, and the replace applies where it now is, unless
    the call says `--if-version V` (below).
  - **`--old-file` / `--new-file` are host flags.** The kit does no I/O: the host reads
    the file and passes its text as `--old` / `--new`.
- **Regexes** are GNU BRE/ERE translated to a linear-time engine, matched leftmost-longest
  as POSIX requires. Refused: backreferences; escapes GNU doesn't define (`\d`).

### `--if-version` on edit verbs (amendment 14)

`--if-version V`: apply only if the doc is still at version V, the version a read printed
(`ReadResult::version`, `ToolOutput::version`, the fence's, `notes.md v1842` on stderr).
For an agent that reads, thinks, then edits: anything that landed in between refuses the
edit instead of being edited over.
- **Every edit verb** through `run_tool`: `sed -i`, `patch`/`apply` (`--dry-run` too),
  `append`, `insert`, `replace` (every mode), `delete`, and every pack verb. `V` is decimal,
  or `vN` as printed. Kit verbs parse it as any long option (`--if-version=V`, a unique
  prefix such as `--if-v`, anywhere before `--`). For a **pack verb**, the kit takes
  `--if-version V` / `--if-version=V` (that exact spelling, before `--`) out of `argv` before
  the pack parses the rest, so packs need no change; a pack verb can't take a value that is
  literally `--if-version`.
- **Checked under the session lock**, in the edit's critical section, with the same check
  and version as `edit`'s `if_version`: nothing can land between the check and the apply.
- **Stale:** `SessionError::Stale { expected: V, actual: W }` (as
  `ToolRunError::Session`), **exit 1**, nothing applied, no new version. It displays as one
  line, `doc changed since V (now W)`, with no doc text. Re-read and retry.
- **Order:** after admission (rights, a declined doc, the edit rate: as `edit`), and **before
  every other refusal**: the approvals backlog (`Held`), the verb's own "no" (no match, not
  unique, a failing patch), a tool error found on the live text, and the claim policy
  (`Claimed`). An `--old` equal to `--new` (a no-op) still checks it. Usage errors in `argv`
  come first, as they are found before the doc is touched.
- **Read verbs refuse it** (`ToolError::Usage`, exit 2: `--if-version is for edit verbs; cat
  is a read (it prints the version)`), whatever the version, so agents learn where it
  applies. `sed` without `-i` is a read. Twice, a missing value or a bad one: exit 2.

`ToolOutput { stdout, stderr_summary, exit, version, changed: Option<EditResult>, fence:
Option<Fence>, notes: Notes, for_edit: Option<Box<ForEdit>> }` (`notes` and `for_edit`:
[amendment 13](#heads-up-notes); print them on stderr only):
- `stdout` is byte-exact (for edit verbs, `patch`'s report, or exact `replace`'s refusal
  report or `--all` count; else empty);
- `stderr_summary`: `notes.md v1842` after a read; `edited notes.md lines 12–18 (+3 −1) ·
  v1843` after an edit (the host adds `as <name>`); `no change to …` / `nothing applied to …`;
- `exit`: 0, or 1 for the tool's "no" (grep found nothing, diff found differences, a patch
  hunk failed, exact `replace` found no match or more than one). A "no" is not an error.

**The fence.** `Fence { nonce, name, version, contributors }`: a fresh
64-bit nonce per call from the OS generator (`/dev/urandom`, or `RtlGenRandom` on Windows;
when that can't be read, a per-process random hasher key mixed with the clock and a counter),
redrawn if it occurs in the output;
`with_nonce(..)` takes the host's own. `begin(prefix, label)` / `end(prefix)` render the
lines; the host picks the prefix (its CLI's name), renders pids (`Sam (person)`) and decides
`--fence` / `--no-fence`. Control characters in names are replaced, so a name can't break a
fence line. The doc's display name is the key's `path`.

**Exit codes** are mapped in one place, the requirements' one table:
`tools::exit::{OK 0, NO 1, USAGE 2, HELD 2, REFUSED 3, NOT_FOUND 4, LEASED 5, STORE 6,
LINK_LOST 7, TOO_OLD 8}`, `ToolError::exit()` (always 2), `ToolRunError::exit()`,
`tools::session_exit(&SessionError)` (total: every variant is listed, see Errors),
`WriteOutcome::exit()` (conflict 1, `BaseExpired` 8), `UndoOutcome::exit()` and
`DiffOutput::exit()`. Exit 8 never carries a retry-after. Usage errors exit 2 for every verb,
where GNU sed and the coreutils use 1.

**History verbs are session methods, not tools**: `undo`, `redo`, `revert`,
`restore`, `version --name`, `log`, `diff --version` and `show --version` need rights the text
tools don't (history, owner) and return structured values the host renders; `run_tool` stays
the pure text verbs.

**One doc per call.** A second file operand is unsupported; a host grepping several docs
runs the verb per doc, passes `-H` when there are several, and combines the exits.

**A pack's own verbs** (amendment 6). `Pack::verbs()` returns `&'static [tools::PackVerb]`:
edit verbs only the pack has (Markdown's `replace-section`). `PackVerb::edit(name, usage,
serves, exits, parse)`: `parse(args)` checks `argv[1..]` before the doc is touched (a
`ToolError`, exit 2) and returns a `PackEdit`, `(doc name, live text, stdin) -> EditOutput`
(`EditOutput::new(text, stdout, exit)`; `text: None` applies nothing, exit 1 for the
tool's "no"). `run_tool` looks a verb up there **only when no kit tool has that name**
(`tools::is_kit_verb`), and runs it exactly like a kit edit verb: needs edit, inside
`edit_with`, one change, caret at its last hunk, one `undo` reverts it, the same
`stderr_summary`. The host routes `<host> doc <verb>` to `run_tool` for these as for any tool.

### Addresses: one grammar

Every verb that names a thing inside a doc parses it with `addr::parse(s, forms)`
(`crates/base/src/addr.rs`), in one grammar whose forms are syntactically distinct:

| Form | Syntax | Example | Class |
|---|---|---|---|
| native ID, scoped | `@<kind>:<id>[/<kind>:<id>]…` | `@sld:256/sp:4` | the format's own |
| minted key | `@k:<key>` (also `key:<key>`) | `@k:r17` | durable |
| Nth | `#N` (from 1) | `#3` | positional |
| line | `LN` (from 1) | `L12` | positional |
| forced name | `name:<text>` | `name:city` | counts only when unique |
| bare word | anything else | `city`, `r17`, `2024` | the context's key, else a unique name |

`forms` (`addr::Forms`) says which of native IDs, `#N` and `LN` the context has; elsewhere
those spellings are bare words (a grid's columns have no lines and no native IDs, so a header
named `L3` or `@timestamp` is a name). **A number never falls back to an index**: `2024` is a
key or a name, never the 2024th anything. The grid verbs read rows as keys, `#N`, `LN` and
`--where`, columns as keys, `#N`, names and words (`table::verbs`).

**Ambiguity is refused with the candidates**: a name, a `--where` or a duplicated
ID that matches two or more things is never resolved to the first (or the topmost). The verb
returns `tools::ToolError::Address` (exit 2, **usage, never a hold**: a host must not print a
permission line for it) carrying `MPC-E170 ambiguous_address`; its message is the verb's own
line (a grid's lists the keys) and `details` is `{"what", "given", "candidates": [{"address",
"position"}]}`: each candidate's most durable address (`@k:c2`) and where it is now (`#2`).
A pack's verbs build it with `addr::ambiguous(message, what, given, &candidates)` and
`ToolError::address(report)`; `addr::unique` is the one-or-refuse lookup. The other address
ids are allocated now and returned from the releases that need them: `MPC-E171
positional_needs_version`, `MPC-E172 address_not_found` (`node`) and
`MPC-E173 stale_cursor` (exit 1). `MPC-E176 line_address_unreliable` refuses `LN` on a
grid whose file holds a lone CR, and `MPC-E177 line_address_unknown` refuses `LN` and `claim
--lines` on one that can't be rendered now (`docs/POSITIONS.md`, "A grid's two line counts").

### Positions are bound to a version (R-1, R-2)

A position (`#N`, `LN`, a line or range, a pack's "the Nth match") means something only in
one version, so an **agent's** edit that uses one names that version:

- **Grid edits (R-1):** `#N` and `LN` (rows, columns, `--at #N`, `--to #N`, a cell's `R,C`,
  `--where`'s column) count in the edit's `--base` version, not the live table: a row or
  column someone inserted or moved after the agent's read never changes the target. The
  element found there must still be live (exit 4 otherwise, as for a key). Keys and names
  resolve live. A base the kit no longer holds (live, a recent read, a stored version) is
  `SessionError::BaseExpired`, exit 8, `MPC-E112`, for a positional edit only; under
  `--if-version V` the live table is V. Agents' grid edits already need one of the two
  (`MPC-E801`).
- **Text edits and pack verbs (R-2):** `insert --line/--after/--at`, `replace` and `delete`
  with `--lines` or `--range`, a `sed -i` script with a line-number address, and a pack verb's
  declared positional address (`PackVerb::positional(find)`, e.g. Markdown's `--nth K`) by an
  agent with no `--if-version`: `ToolOptions::positional` decides. `PositionalMode::Warn`
  (this release's default, `tools::POSITIONAL_DEFAULT`) applies it as before and adds one line
  to `ToolOutput::warnings`, for stderr:

  `note: --lines 3,4 is a position, and this edit names no version: it applied to the live
  text; a later release refuses it (positional_needs_version, MPC-E171). Pass --if-version
  with the version you read, or name the target by key.`

  `PositionalMode::Refuse` refuses it: `ToolError::Address` with `MPC-E171`, exit 2, nothing
  applied, `details.address` and `details.verb`. **The next kit release flips
  `POSITIONAL_DEFAULT` to `Refuse`.** `append`, `--line $`, `--after $`, `--after 0`, exact
  `replace`, `patch` and pattern-addressed `sed -i` are not positions. People's edits are never
  checked: they act on what they see.

### A pack's refusals, by id

A pack's verb that refuses (nothing applied) reaches the host as data: `ToolOutput::refusal`
holds an `ErrorReport` with an id, and stderr's summary ends with it.

- **Registered ids.** A pack lists its refusals with `Pack::errors`: each an
  `ErrorEntry::pack(id, name, exit, message, next)`, the id `<PACK>-Ennn` (the pack's name
  upper-cased: `DECK-E001`), stable forever as the kit's ids are, the name the snake_case code
  its verbs print. `.step(verb, args, why)` adds what to run next, as data.
  `Registry::for_pack` checks them: the id's form, no id or name twice, snake_case names, an
  exit from the kit's refusals (1 to 8). A verb refuses with `StructOutput::refused(&entry,
  why, next)`, plus `.detail(key, value)`: stdout is the text form packs already print,
  `refused: <name>: <why>` then `next: <next>`, the exit is the entry's, and the report has the
  entry's id, `why` as its message, and the details `code`, `next`, `verb` and the pack's own.
- **The text form, before a pack registers.** A verb that prints `refused: <code>: <why>` itself
  with exit 2 is reported under the pack's entry named `<code>` (with that exit), or else as
  `MPC-E823 pack_refused`, with `code` and the `next:` line as details. The text and the exit are
  unchanged either way.
- `explain <PACK>-Ennn` and `capabilities` (given the pack's registry) show a pack's entries; a
  pack's verbs list them among the ids they can return. Its refusals also make a refusal frame
  on the keyed watch, as the kit's do.

### A call's result as data (`mpc.result/1`)

A call can return its result as one JSON object instead of text: `ToolOptions::result_json(true)`
(the host's choice, any verb `run_tool` runs), or `--json` on a pack verb's command line (the kit
takes it out of the verb's arguments, before any `--`). `ToolOutput::result()` holds it and
`stdout` is its JSON, one line; stderr's summary is as in text. **Text stays the default**:
without it, stdout, the summary and the exit are what they were. A verb that already takes
`--json` itself keeps it (`PackVerb::takes_json`; the kit's grid `cell get --json`, the tier-0
index verbs): its JSON is unchanged, and the result shape is the host's option, which holds that
output as the result's `data.text`. The next kit release makes the result shape what `--json`
gives on those verbs too.

The object (`tools::RESULT_SCHEMA` is `mpc.result/1`; its fields in `tools::RESULT_FIELDS`
order):

| Field | What |
|---|---|
| `schema`, `verb`, `kind` | `mpc.result/1`; the verb's registry name; `read` or `edit` (null when the call named no verb) |
| `ok`, `exit` | the exit is 0; the exit, as in text |
| `version` | a read's `{read}`; an edit's `{base, after, if_version, base_given}`: the version the verb computed on, the version it made (null when it made none), the call's `--if-version` and `--base` |
| `changed` | null when nothing changed; else `{counts, units, units_more, lines, bytes}`: counts per structured root; each unit the change wrote (at most `tools::UNITS_MAX`, the rest counted); a text edit's line ranges and counts; `bytes` null (a tier-0 verb's: [Verbs on a blob doc](#verbs-on-a-blob-doc)) |
| `data`, `data_schema`, `data_spec` | the verb's payload (`StructOutput::data`; `data_schema` is `typed`), else its stdout as `{"text": ...}` (`text`); `data_spec` names the typed data's shape and its version, `<name>/<version>` (`StructOutput::data_spec`), or is null |
| `page` | `{next: {verb, args}}`, the call that reads the next page (`StructOutput::next_page`; a tier-0 verb's `BlobVerbOut::next_page`), or null. A call in text has it too: `ToolOutput::next_call` |
| `error` | the refusal as `explain --json` has it (`ErrorReport::to_value`), or null |
| `conflicts` | a `--base` conflict's units: `{address, root, key, field, facet, by, change}` |
| `notes`, `warnings` | each heads-up note as data (its line in `text`); the call's warnings |
| `view` | where an edit's change is, as of `version.after` (`session::ViewAt`, below); null when it made no change |
| `dry_run` | whether the call was a dry run ([Dry run](#dry-run-one-contract-for-every-tier)); false on every other call |

A tier-0 batch's result has one more field, `batch`, after `dry_run` ([A batch of verbs](#a-batch-of-verbs)).

- **A changed unit** (`tools::ChangedUnit`, also `ToolOutput::changed_units`) is `{address,
  root, key, field, op, before, after}`: a list element by its address (`Pack::address_of`); a
  field of a composite map (`Pack::composite`: the key `<element>\x1f<field>`) split into its
  element's address and the field; any other map key as it is. `before` is the value the doc
  held, `after` the value written (null for none).
- **Every outcome is one object.** With the result asked for, a refusal the call would return
  as an error (a stale `--if-version`, a `--base` conflict, a usage error) is `Ok`: the result's
  `error` with its exit, and `ToolOutput::refusal` holds the same report.
- `StructOutput::data(value)` and `VerbCtx::json()` let a verb return typed rows; its stdout is
  unchanged. `StructOutput::data_spec(name, version)` names their shape, as `timeline.clip-list/1`:
  the version changes when a field of the shape is renamed, removed or given another type, never
  for a new field. A name is 1 to 64 bytes of `[a-z0-9._-]`, starting with a letter or digit. `StructOutput::next_page(verb, args)` gives the next page's call: as data (`page.next`), and
  in text as `ToolOutput::next_call` (`NextCall`: the verb and its arguments; `argv()` the two as
  one list), so a host can print its own paging hint; the verb's stdout is its own either way.
- **Versioning.** A new field never changes `mpc.result/1`; a field renamed, removed or given
  another type does. `capabilities` names it (`result_schema`).
- **Where a change is: `view`** (`session::ViewAt`, also `EditResult::view`). The addresses a
  person's view and a still use, so an agent can read back exactly what it changed or ask for a
  still of it: `{address, containers, units, units_more, cells, lines, time}`.
  - `containers`: every live container the change touched, in the order of its ops, each once;
    `units`: the elements it touched in the list root of the last one, in order (at most 256,
    the last ones; the rest counted in `units_more`), each with `live` (false: the change
    deleted it). They are the focus and selection an agent's verb gives its presence ("An
    agent's verbs move its presence"), from the same reads.
  - `address`, the **primary view address**: the verb's own (`StructOutput::viewing`) when the
    grammar reads it; with a 3D slot (`ViewSchema::space`) the last live unit touched; else the
    last container touched; a container the change deleted gives the next live one in its list,
    else the previous one; a text doc's innermost named span holding its first changed line
    (`Pack::text_units`, as a Markdown heading's section), else `L<first>`; a grid verb's cells'
    container; null when nothing it touched has a place.
  - `cells`: a grid verb's cells (`StructOutput::writing`), as its agent's `cells` presence;
    `lines`: a text change's line ranges in the new text, each with its address `L<first>`;
    `time`: the playhead the verb set (`StructOutput::time_position`).
  - **An agent's verb moves its view address there** (as its focus and selection), so a person
    sees where the agent is working; a person's, a watcher's never moves, and following an
    agent is the person's own choice.
  - Worked out after the change applied, under its lock, only when the call asked for its result
    or an agent's verb made it. A host's own calls ask with `EditOptions::view`,
    `WriteOptions::view` and `UndoRequest::view`.

### Dry run: one contract for every tier

A **dry run** is an edit call made with `--dry-run` (on the command line; the kit takes it out of
the verb's arguments, as it does `--if-version`) or with the host's dry-run option. It runs the
call up to its commit and stops there, so an agent can show a person exactly what it is about to
do. One contract holds for every verb that takes it, on a live doc and on a tier-0 doc, and
neither tier may weaken it. Each verb that takes `--dry-run` says so in its usage and in
`capabilities`; the result's field for it, `dry_run`, is in the `mpc.result/1` table above. Today
the verbs that take it are a file type's own verbs on a tier-0 doc
([Verbs on a blob doc](#verbs-on-a-blob-doc)); on a live doc no verb takes it yet.

**The result** is the real run's result as it would be at this head, with only these
differences:

- it says it is a dry run, and the version it made (`version.after`) is null;
- `changed` is what the real run would change: the same counts, units, lines and (tier 0)
  bytes, with the same values;
- on a tier-0 doc it gives the digest of the bytes the real run would store;
- stderr's summary reads `would edit <name> (...) · v<head> (dry run, nothing applied)`.

Everything else is the same bytes as the real run's: stdout, the exit, `data`, `error`,
`conflicts`, `notes`, `warnings`, and the result's view of the change (where it is), which a dry
run reports but never sets: nobody's view, focus or selection moves.

**What a dry run promises:**

1. **No write.** No change or version is recorded, no blob is committed, no conflict copy is
   made, the file on disk isn't written, and no index row is stored.
2. **No lease change.** It takes no lease (not even the one a write takes for its own length).
   A lease someone else holds is checked as the real run checks it, and refuses the same way.
3. **The same refusals.** Every check the real run makes before its commit runs, in the same
   order, with the same id, exit, `next_step` and `conflicts`: rights, a declined file, agent
   writes, the lease, a verb that needs the caller's lease, `--if-version`, `--base`, the claim
   policy, the pack's own refusals, the kit's checks of the pack's output, and every size
   limit. The only check a dry run can't make is the commit's own recheck (the doc moved while
   the call ran), which the real run reports itself.
4. **No trace.** No log, history or activity entry; no change, version or audit event beyond a
   read's; the caller's presence, view region and time don't move, and no person's view
   follows it; no claim starts or ends; no refusal is recorded on a watch; no index job is
   asked for; storage it used is released. It is **charged as a read**, never from the edit
   rate bucket, so a dry run followed by the real run can't make the real one wait.
5. **Equal to the real run.** For the same connection, the same head, and the same arguments
   and input, the real run with `--if-version <head>` gives exactly the dry run's result but for
   the differences listed above; on a tier-0 doc it stores the bytes whose digest the dry run
   gave.
6. **The pack can't tell.** No flag reaches a pack's verb: it computes the same thing either
   way. A verb whose answer differs between two identical calls is a pack bug.

**What it doesn't promise:** that the real run succeeds later. When the doc moves, the real
run's guards decide, and the agent runs the dry run again. On a tier-0 doc, the real run may
carry `--expect <digest>`: it then refuses, writing nothing, unless the bytes it would store
are the ones the dry run showed.

**Rows** (the kit's harness, over every pack's edit fixtures, each with a planted fault it must
catch at the step it asserts):

- **the dry run matches the real run:** stdout, exit, `error`, `conflicts` and `data` are equal,
  and the dry run's `changed` equals the real run's effect **computed independently** (on a live
  doc, a by-key diff of the views before and after; on a tier-0 doc, the byte ranges and the
  structure-index diff between the two stored versions), and its digest is the stored bytes';
- **a dry run leaves no trace:** the version, the log, the blob versions, the file's bytes and
  stat, the lease, the rate bucket, presence and view region, claims, the events a subscriber
  sees, the index rows and the blob store's open writes are all unchanged;
- **a dry run refuses alike:** for each refusal fixture, the dry run's error equals the real
  run's (id, exit, `next_step`, `conflicts`);
- **the pack's verb is pure** (each pack): two identical dry runs, then the real run, agree.

`patch --dry-run` came before this contract and keeps its own rule (it applies nothing, and
takes a rate-limit token) until it is brought under the contract, a change of its own.

## Status and the pool

- `status()` is metadata only and needs no connection. It returns
  `Status { key, version, participants (distinct pids), connections, log_entries,
  estimated_bytes, declined, disk }`. When `declined` is set, edits are refused with
  `Declined`. `disk` is `None` without a file, else a `DiskState` (see Disk sync).
- `SessionManager::stats()` returns `PoolStats { loaded, estimated_bytes, budget_bytes,
  unloaded_total }`.
- `SessionManager::expire_idle()` returns `(DocKey, ConnId, pid)` for each connection closed.
- A session's estimate is its encoded state (snapshot plus log, plus the disk-sync state for
  a file) × `memory_factor` (20). The host exposes `memory_budget_bytes` (256 MiB) as its
  knob.

## Timers (v0.10.1)

The kit's production timers (`k2_mpc_base::timers`) count calls and time them on a fixed list
of paths. They are in **every build** (no feature, no test-only hook) and **off by default**.

- **Switching:** `timers::set_enabled(true)` or `set_enabled(false)`, at any time,
  process-wide. A call already running when the switch flips is timed by the state it
  started with.
- **Cost:**
  - Off, a timed path costs one relaxed atomic load and a branch: no clock read, no
    allocation, no store.
  - On, it costs two clock reads and four relaxed atomic adds.
  - `timers::calibrate(rounds)` measures both on the machine it runs on, on a private
    histogram.
- **Process-wide:** one registry per process, shared by every manager, store and doc in it.
  A host runs one manager; a process with several sees their sum.
- **Reading:**
  - `timers::read(path) -> (count, total_ns)` doesn't allocate. Read it before and after one
    call (single-threaded), and the difference is that call's exact time on the path. That is
    how a harness takes the durable commit (`store.txn_commit`) out of an edit, as the Yrs speed
    baseline asks.
  - `timers::snapshot()` (or `SessionManager::timers()`) returns per path: count, total, the
    longest call, p50/p95/p99 and the non-empty buckets.
  - `timers::reset()` sets everything back to zero.
  - `timers::HOOKS` says whether the build has the test-only hooks (`differential`,
    `conformance`); every snapshot carries it.
- **Precision:** the histogram has 16 buckets per power of two. A percentile is the midpoint
  of its bucket, within about 3% of the true value. Below 16 ns, each nanosecond has its own
  bucket. Calls of 2^36 ns (about 69 s) or more share the last bucket, which reports the
  longest seen.
- **Where they sit:** at the kit's seam, never inside the engine, so every engine is
  measured at the same points. A path's name never changes once released; the list grows.
- **`prof!`:** the test-only `prof!` scopes (`differential::profile_take`, the soak's
  profile) are a separate, finer developer profile, and stay as they were.

| Path | Where | What it times |
|---|---|---|
| `edit_as` | `Doc::edit_made`, the body `Doc::edit_as`, `Doc::edit_applied` and the session share | one change applied to an engine doc: the session's, a disk replica's or a bare doc's |
| `commit` | `Session::commit` | a change's commit: store, then bookkeeping (every mutating verb's tail) |
| `commit.store` | `Session::commit_rows` | a change's store transaction: its rows and the commit, with the wait for the disk when the commit makes them durable (every commit at `Immediate`; with grouped commits, the one that closes a group) |
| `store.txn_commit` | `DocStore::commit_changes` | the durable transaction commit alone (left out of the Yrs speed baseline's ratios) |
| `blame` | `Session::blame` | blame of a line range or the whole doc |
| `prov.lookup` | `undo::plan`, per region | undo's and revert's provenance lookups for one region: the window's roots and the region's revert, which asks which roots are live. One block, because a single lookup (about 160 ns, release) costs about what a running timer does |
| `prov.rebuild` | `Session::prov` | the provenance map built from scratch (the first need after a load) |
| `write_back` | `Session::write_back` | a write-back of a doc with a file (render, replica, file), whether or not it writes |
| `write_back.file` | `Session::write_back` | its atomic file write alone |
| `write_base` | `Session::write_base_with` | `write --base` on a text root |
| `write_base.base_text` | `Session::write_base_with` | the text at the base version (Yrs' stand-in for `changed_since`) |
| `write_base.merge` | `Session::write_base_with` | the three-way merge |
| `load` | `Session::load` | a stored doc loaded into a session |
| `load.store_read` | `Session::load` | its store read (snapshot and log) |
| `load.doc` | `Doc::from_store` | an engine doc built from the store's bytes (a load's, or any caller's) |
| `join` | `Session::join`, `join_shared`, `join_replacing` | a connection joining |
| `ingest` | `Session::ingest` | an outside save merged into a text doc |
| `ingest.diff` | `Session::ingest` | per root: the save's diff against the synced text |
| `ingest.merge` | `Session::ingest` | per root: the three-way merge with the live text |
| `ingest.canon` | `Session::ingest` | per root: the merge trimmed and made canonical |
| `tick` | `SessionManager::tick` | the host's tick |
| `tick.history` | `SessionManager::tick` | per loaded session: history work |
| `tick.disk` | `SessionManager::tick` | per loaded session: the stat backup and a due write-back |
| `undo.plan` | `undo::plan` | undo, redo and revert planning on text roots |
| `undo` | `Session::undo_with`, `redo_with` | an undo or redo |
| `revert` | `Session::revert` | a revert by change |
| `notes.deliver` | `Session::drain_notes` | notes delivered to a member, by `take_notes` or on any verb's reply. A text doc's are timed only when the member has notes waiting; a grid's on every drain (its store mirror) |
| `notes` | `Session::take_notes` | `take_notes` |
| `events_since` | `Session::events_since` | the Live editor's catch-up |
| `events_since.window` | `Session::events_since` | its window, read from the store |
| `grid.write_base` | `Session::write_base_grid` | `write --base` on a grid |
| `grid.ingest` | `Session::ingest_structured` | an outside save merged into a grid (reconcile) |
| `grid.undo.plan` | `Session::plan_step` (grids) | undo planning on a grid, per step |

**Not timed here:**
- `fork(V)` and `changed_since(V)`: no Yrs path; the native engine adds them at the seam.
- Memory: the performance harness's counting allocator and
  `SessionManager::stats()`.

**Tests:**
- `tests/timers.rs`: each path counts exactly once per call that reaches it (`prov.lookup`
  once per region, so at least once). A path without a row there fails the test. Nothing counts while off.
- `tools/timers-check`: the timers in a host's build, with no features.

## Closing a doc's live session (the host)

`SessionManager::close(key, reason)` closes the doc's live session now, text or tier 0, **even
with members**: a host switching a file type off, for instance. `close_where(reason, |key, pack|
..)` closes every loaded doc it picks, by key and pack (the text pack's schema name, or
`BLOB_DOC_PACK` for a tier-0 doc), and returns the keys, sorted. `reason` is the host's code
(for example `core_off`); the kit's words stay generic, and the host says why in its own.

- **Nothing acknowledged is lost:** a pending write-back is written first, as on an unload.
- **Everyone is told:** every roster subscription gets `RosterEvent::Closed { reason }` as its
  last event (after what the roster owed), then ends; the host gets `AuditEvent::SessionClosed {
  key, connections, reason }`, naming each connection and pid, as `DocDeleted` does.
- **Every later call** on the closed session, `file_changed` and `check_disk` included, fails with
  `SessionError::Closed { reason }` (`MPC-E519`, exit 1): "the host closed this doc's live
  session (core_off)".
- **Outside saves stop merging:** the session is out of the pool, so `tick` doesn't reach it. A
  save made while it's closed is taken in by the next open, as any outside save made while a doc
  wasn't loaded (`kit:external`).
- **Waiting outside-save notes** are kept for the next open, as on an unload.
- **The kit doesn't remember the close.** Opening the doc again is the host's decision; the
  next `open` / `open_file` works as usual.

## Deleting docs

`SessionManager::delete_doc(&key)` and `delete_space(space)` delete docs (text and tier 0)
for good:

1. Every **loaded** session of those docs closes first, under the pool lock (no open can
   race it), with no write-back and no compaction. Its participants are told with
   `AuditEvent::DocDeleted { key, connections: Vec<(ConnId, pid)> }`; their subscriptions end
   (the receivers disconnect), a lease ends with it, and every later call on a handle the host
   still holds fails with `SessionError::Deleted` (exit 4).
2. Then **one store transaction** per call erases every kit row of those docs
   (`DocStore::delete_doc(id, now_ms)` / `delete_space(space, now_ms)`, also callable
   directly): `paths`, `docs`, `snapshots`, `updates`, `clients`, `client_kinds` (what each
   agent's or own replica's client ID was minted for), `versions`, `approvals`, `sync` (the
   disk replica), `doc_keys`, `changes`, `reverts`, `revert_index`, `revert_carry`,
   `revert_stats`, `blob_versions`, `blob_sync`, `blob_approvals`, `doc_blob_refs`. A blob
   doc's versions, and a doc whose values name blobs ([Blob references](#blob-references)),
   **release** their blob references (the blob's grace starts then), so `BlobStore::gc` removes a
   blob nothing else references once `gc_grace_ms` has passed; a blob another doc still uses
   stays.

Left alone: the file on disk (the host's: the kit neither writes it back nor removes it), the
host's table (`host`: the kit never erases it), the store's `meta` (doc ids are never reused)
and the space's blob key (`BlobStore::purge_space_key` destroys it and every blob of the space
at once). `delete_doc` on a key with no doc is `NotFound`; `delete_space` returns the keys it
deleted (empty when none). On a store error nothing is erased (a closed session reopens on
the next `open`). A key can hold a new doc right after.

## Erasure

Agents paste secrets and people paste personal data. **Purge** removes content from
everything the kit holds for a doc; **participant erasure** removes a person from its
attribution. Both are owner only (`Rights::owner`; others get `Forbidden { need: Owner }`
and `AuditEvent::Refused { action: Purge }`) and audited as metadata only.

**The erasure limit.** A purge holds against the store as it stands, not against an older copy
of it. On the native engine, a purge holds against changes made to the store in place: a
purged record put back, or any record edited where it stands, is refused when the doc loads.
It does not hold against restoring an older copy of the store, or a copy cut short at its end:
such a copy loads as the doc was before the purge. On either engine, an older copy of the store
file holds what it held when it was taken. Erasing backups and older copies is the host's job.

### Purge removes history, not live text

What the doc says **now** stays; every other copy goes. To take text out of the doc as well,
**edit it out first, then purge**: the deletion is an ordinary attributed change, and the
purge then removes the text from that change's record too. `PurgeRequest::and_remove` does
both for a text scope: it deletes every live copy of the text as the owner's change (which
needs edit too), then purges, under the session's lock (no other call interleaves). It is two
store transactions: a crash between them leaves the deletion done and the purge not.
**Retrying the same request completes it**: with no live copy left, `and_remove` deletes
nothing (`removed: None`) and the purge runs; a purge repeated after a complete one changes
no content (it is idempotent).
`PurgeOutcome::live_matches` counts the spans of live text the purged content still matches
(whole or by an 8-byte window): non-zero means it is still in the doc.

### `Session::purge(conn, PurgeRequest) -> PurgeOutcome`

`PurgeRequest::new(scope)` (`.and_remove()`), with `PurgeScope`:

| Scope | Taken whole | Searched for elsewhere |
|---|---|---|
| `History` | every revert record and every version's content: the whole history before now | (nothing needed) |
| `Changes { from, to }` | those changes' revert records | the text they inserted and deleted (pieces of 8+ bytes) |
| `Versions { from, to }` | those versions' content (entries and names stay) | the text of the changes between them |
| `Text(String)` | (none) | the text (`purge --text`, read from stdin), at least 8 bytes |
| `Participant { pid, pseudonym }` | the revert records of every change `pid` authored | their text; plus the renaming below |
| `Cell { row, col }` (tables) | every value the cell held, in every version and record | those values |
| `Row { row }` (tables) | every value of every cell keyed by the row, under any column | those values |

"Searched for" means: wherever any **8-byte window** of the text appears in a version's text or another change's revert record, that span or hunk is
redacted too, so a copy made by a later change, a version cut while it was live, or the
record of the change that deleted it are reached. `Debug` of a request never prints the
text. Bad scopes: `NoSuchChange(n)` (4), `BadEdit` (exit 2: `and_remove` without a text
scope; a `Text` shorter than 8 bytes, which would match innocent text across the whole
history: "purge text of at least 8 bytes, or purge by change/version/participant"),
`BadParticipant` (an empty or `kit:` pseudonym, erasing yourself).

In order, under the session's lock:
1. **The file is written back** (after merging any outside edit), so it holds the live text
   and the sync replica is the live doc.
2. **Every undo and redo stack of the doc is cleared** (spec U19): each holder's next undo or
   redo says `UndoOutcome::ClearedByPurge`. The read-base cache is dropped (a pending
   `write --base` gets `BaseExpired`).
3. **One store transaction** (`DocStore::purge_doc`):
   - the **log**: every entry up to now becomes `redacted {byte length}` (author, client,
     time, surface and `on_behalf_of` stay); a **snapshot** re-encoded from the live doc
     replaces what they held. The engine runs with GC on, so deleted text is
     not in that state: items keep their ids and lengths, not their content (a
     replica synced before the purge still merges);
   - **versions**: the targeted ones lose all content, the others the matched spans; the
     entry, its name and its authors stay, with `VersionInfo::redacted` (root, start,
     length, in the coordinates of the text before any purge). `show`, `diff` and `restore`
     see the text without the spans (a restore restores everything else); such a version is
     never a `write --base` (`BaseExpired`);
   - **revert records**: targeted and matched hunks are blanked and marked redacted; a
     `revert` over one is a conflict of kind `ConflictKind::Erased` (with empty `base` and
     `ours`); change summaries (`log`) keep every change's id, author, time and hunk lengths;
   - the **sync table**: the replica and its hash; any write-back in flight is dropped;
   - the doc's **hash key** is replaced, so every earlier keyed hash of it (synced, own
     writes) means nothing: an echo of a write made before the purge is an outside edit.
4. The in-memory doc and replica are reloaded from what was stored; own-write hashes are
   forgotten.
5. **The store file is rewritten** (below), so no freed page keeps a purged byte.
6. `AuditEvent::Purged { key, by, scope: PurgedScope, counts: PurgeCounts }`: the scope
   without its text (`Text { bytes }`, `Participant { pseudonym }`, `Cell { row, col }` and
   `Row { row }` by key), counts only.

### Structured docs (grids)

Content is **values**: a map's values and a list's element values, so a table's cells
(**hidden ones too**: cells of deleted rows and columns), its column names, and any value of
another structured root. Purge reaches them in typed versions, revert records (version 3),
the log, the snapshot, the sync replica and the file, and redacts a value **whole** (a
register has no sub-value identity): in a version it becomes empty, with a
`VersionInfo::redacted` entry `{root}/{key}` (start 0, the value's byte length); in a record
the op's values before and after become empty and the op is marked redacted, so a revert or
undo turning that value back is a conflict of kind `ConflictKind::Erased` (an insert, delete,
restore or move over it plans as before: it needs no value). A value overwritten in the live
doc is gone from the re-encoded state (GC on). `Text` matches every value, live or hidden,
whole or by 8-byte window (so a secret split across two cells is reached through each half of
8+ bytes); `and_remove` sets each live or hidden value holding the text to that value without
it (one owner's change), and `live_matches` counts the values the purged content still
matches. Keys are identities, not content: they stay. `PurgeCounts::values` counts the values
redacted.

`PurgeOutcome { counts, live_matches, removed, not_reached, rewrite }`. `PurgeCounts`:
`log_entries`, `versions`, `revert_hunks`, `bytes`, `values` (structured), `attributions`, `undo_batches`,
`read_bases` (and the tier-0 counts below: `blob_versions`, `blobs_removed`,
`conflict_copies`, `approvals`). `not_reached` lists `NotReached::ALWAYS` and what
applied to this purge (below); the host prints it with `NotReached::describe` and tells the
owner to **rotate the secret**.

A store upgraded from format 2 keeps a doc's plain SHA-256 sync hash until that doc is next
opened with its file (the hash is re-keyed when the file is read) or purged.

If the file can't be written back (missing, declined, this session has no file, or the pack
can't render the doc: an `AuditEvent::DiskError`, and the purge goes on), it still holds the
text as last written, and so does the sync replica the kit keeps of it (re-encoded, its hash
re-keyed or blanked): `NotReached::File`. Attach and flush the file, then purge again: the
write-back replaces the replica, and the purge's rewrite takes the freed pages that held it. Targeted changes whose records already left the revert window can't be identified:
`NotReached::ChangesOutsideWindow(n)` (purge by text, or `History`).

### Participant erasure (U20)

`PurgeScope::Participant { pid, pseudonym }` replaces `pid` by `pseudonym` in the log, change
summaries, revert records, approvals (author, person, settler), versions' authors and the
client table, keeping every count, and purges the content of their changes as above. The
erased person's connections are removed (`Left { Kicked }`) and their undo history dropped
(every other stack is cleared anyway, U19). The turns and verbs of their changes, and of every
change an agent made on their behalf, are removed ([Turns](#turns),
[Verbs](#verbs)). The pseudonym is the host's choice; the audit
event carries only it.

### No bytes behind: the store file rewrite

`DocStore::rewrite_file() -> RewriteReport { bytes_before, bytes_after, rows }` copies every
row of every kit table into a fresh redb file beside the store (`<file>.rewrite`), commits it
(durable), renames it over the store file (atomic: the path names the old store or the new
one, never a partial one), syncs the folder, and closes the old file. The new file is written
only from rows that exist at that moment, so it holds no byte of anything deleted or redacted
before. A crash before the rename leaves the old store whole and the temp file, which `open`
removes. Every other store call waits while it runs (a full copy): it is for purges, not
routine use; a host may call it too. A table the kit doesn't know stops it (error) rather
than being dropped.

**Why not redb's compaction:** `Database::compact` relocates live pages towards the start of
the file and truncates the tail; it doesn't zero freed pages, and redb never updates a page
in place (copy-on-write), so a deleted row's bytes stay in freed pages until reused. The tests
show a deleted row is still in the file until the rewrite.

**What the rewrite doesn't reach:** the old file's disk blocks are released to the file
system, not overwritten (raw-device forensics, until reused); APFS snapshots and backups
taken before; an older copy of the store (the erasure limit, [above](#erasure)); the kit's
process memory (freed, not scrubbed).

### The byte scan

`DocStore::scan_for(needles: &[&[u8]]) -> Vec<Finding { needle, offset, len }>` scans the raw
store file (with the store's write guard, so no commit lands mid-scan); `store::scan_file`
and `store::scan_bytes` scan any file or bytes. A needle matches **whole or by any 8-byte
window** (`MIN_MATCH`), so a secret typed in two batches, or split across two records or
pages, is still found; matches of one needle are merged. A scan reports, it never judges:
gate tests plant random 32-byte secrets and expect zero findings; a production check shows
findings outside live text to a person (a short needle can match innocent text).

### Tier 0

`BlobSession::purge(conn, Some(version))` purges one version; `None` the whole history
(every version but the current). Owner only. The **current version is refused**
(`StoreError::CurrentVersion`, exit 2: write or restore another first). Each purged version
keeps its entry (who, when, why, `size`) with `BlobVersion::redacted` set and the zero id:
its keyed id is a digest of the content, so it goes too. Reading or restoring it is
`StoreError::PurgedVersion` (exit 4). The file is written back first. A released blob that
nothing else references is removed **at once** (index and file, no GC grace); one still
referenced (the same bytes in another version or doc of the space, or a pack's `retain`)
stays: `NotReached::SharedBlobs(n)`. The doc's recorded **conflict copies**
(`BlobVersion::conflict_copy`, beside its file or in the host's `conflict_dir`) are compared by keyed id: a copy whose bytes
are a purged blob is deleted (`counts.conflict_copies`); others (edited since, or the current
content) are left (`NotReached::ConflictCopies(n)`). `BlobSession::conflict_copies(conn)`
lists the recorded copies that exist (needs history), for a byte scan. The store file is
rewritten after. Blob ids stay keyed per space; `BlobStore::purge_space_key` still destroys a
whole space. A purged on-behalf version's **approval record** is reached and kept, as its
entry is: it holds only who (the agent), for whom, the state, who settled it and when, never
content or a blob id, so nothing in it quotes the content (`counts.approvals`; the byte scan
test checks the content and the blob id, raw and hex, are gone from the store file, the blob
folder and the workspace).

A text doc **promoted from tier 0** (v0.9.2, [Tier 0 → text](#tier-0--text-v092)) keeps its
purged blob versions purged and imports nothing of them. Its kept tier-0 versions are purged
with `Session::purge_tier0` (owner) or by a `PurgeScope::History` purge; other scopes report
`NotReached::Tier0History(n)`.

### What purge does not reach

| Copy | Reached? | How |
|---|---|---|
| Update log, snapshots, versions, revert records, read-base cache, undo/redo stacks, sync replica and its hash, in-memory doc and replica, own-write hashes | **Yes** | above; the byte scan checks the store file |
| The doc's file | **Yes**, when it can be written back | otherwise `NotReached::File` |
| A pack's carrier (the file's bytes as last read or written, a blob) | **Yes**, when the file can be written back: the purged doc becomes the carrier and the old one is removed at once | otherwise `NotReached::File` ([The carrier](#the-carrier)) |
| A version's carrier (the file's bytes as of that version) | **Yes**: dropped for each version the purge erased or whose carrier holds a purged text, the blob removed at once | a blob still referenced elsewhere, or a put waiting for it: `NotReached::SharedBlobs` |
| Tier-0 versions, blobs, kit conflict copies | **Yes** | `BlobSession::purge`; shared blobs and changed copies are reported |
| Old store file pages | **Yes** | the rewrite; its released disk blocks are not (`FreedDiskBlocks`) |
| Echo-suppression hashes | **Not kept** | in memory, keyed, expire after 60 s, forgotten by a purge |
| Connected clients (`purged` frame), offline clients | **Not yet** / when they reconnect | the wire isn't built; `OfflineClients` |
| The host's own rows (`host_*`) | **No** | opaque to the kit: `HostRows` |
| An older copy of the store file (a backup, a snapshot, a copy taken before the purge) | **No** | it loads as the doc was then; erase older copies (the host's job) |
| Git history; agent transcripts and terminal scrollback; Spotlight; APFS snapshots and Time Machine; synced-folder history; K2 backups made before the purge; other apps and sent notifications | **No** | outside the kit: `NotReached::ALWAYS`; **rotate the secret** |

## Limits (`Config`)

| Field | Default | Effect |
|---|---|---|
| `blob_index_max_bytes` / `blob_index_max_nodes` / `blob_index_max_stored_bytes` | 2 GiB / 100,000 / 64 MiB | [The structure index](#the-structure-index)'s caps: the file size a job runs for, nodes in one index, a row's stored size |
| `blob_verb_max_bytes` / `blob_verb_max_spans` / `blob_verb_max_insert_bytes` | 256 MiB / 1,000,000 / 256 MiB | [Verbs on a blob doc](#verbs-on-a-blob-doc): the version a whole-file verb reads, the ranges and the new bytes of one plan |
| `editor_window_ms` | 30 s | editor role window |
| `outside_note_window_ms` / `outside_note_text_keep_ms` | 24 h / 24 h | [When an outside save removes someone's text](#when-an-outside-save-removes-someones-text): the rule's window, and how long a note holds its text |
| `idle_leave_ms` | 60 s | connections without a hold close |
| `away_after_ms` | 60 s | not visible → away |
| `read_bases_max` / `read_base_ttl_ms` / `read_bases_max_bytes` | 64 / 30 min / 16 MiB | `write_base` bases |
| `undo_depth` / `undo_max_bytes` | 100 / 4 MiB | undo history, per pid per doc (spec U6) |
| `undo_group_idle_ms` | 1 s | a person's undo group closes after this idle (spec U3 (a); 0: never merge) |
| `idle_version_ms` | 2 min | idle version after the last change |
| `agent_version_lines` / `agent_version_percent` | 20 / 10 | version before a large agent edit |
| `version_keep_all_ms` / `version_hourly_until_ms` | 30 / 90 days | retention bands |
| `version_max_count` / `version_max_bytes` | 500 / 64 MiB | version cap per doc |
| `revert_keep_ms` / `revert_keep_changes` / `revert_max_bytes` | 30 days / 10,000 / 64 MiB | the revert window |
| `pending_max_records` / `pending_max_bytes` | 1,000 / 16 MiB | the pending on-behalf cap (`approvals_backlog`) |
| `history_tick_ms` | 1 min | how often `tick` runs retention and the window per loaded doc |
| `edit_rate_per_s` / `edit_burst` | 10 / 10 | Edit calls per **pid** per doc, across their connections. A token bucket on the host clock; the bucket survives leave and rejoin. Over the limit → `RateLimited { retry_after_ms }`. A call takes a token once rights pass, even if it then fails. |
| `subscriber_queue` | 1024 | events per subscriber |
| `roster_interval_ms` | 250 ms | the roster push's coalescing interval (at most one delivery per doc per interval) |
| `roster_queue` | 256 | roster events per subscriber, and recorded between two deliveries; past it, a fresh `Snapshot` |
| `participants_max` | 32 | distinct participants with presence per doc; a new pid past it watches (read-only, counted, `MPC-E305` on edit) until the host promotes it |
| `writers_max` | 0 (no cap) | writers per doc ([The writers cap](#the-writers-cap)); a connection that would need a new writer past it reads only (`MPC-E908` on edit); the near-cap notice comes at 80% of it, or of 8,192 without a cap |
| `compact_entries` / `compact_bytes` | 1,000 / 2 MiB | compact after an append: from `compact_entries` entries once the log's bytes are at least a quarter of the snapshot's (v0.9.8: its cost per change stays constant as the state grows), always at 8 × `compact_entries` entries or at `compact_bytes` bytes |
| `unload_compact_entries` | 100 | compact on unload |
| `memory_budget_bytes` / `memory_factor` / `idle_unload_ms` | 256 MiB / 20 / 10 min | the pool |
| `host_release` (`Config::release`) | 0 (the kit's own) | the host's release of freed memory after a native cut, after an unload's cut and after a tick that wrote a doc back (`HostRelease`) |
| `release_after_write_ms` | 30000 | after a tick that wrote a doc back, the same release runs, at most once in this many ms, and not when the tick's cut already ran it (`TickReport::memory_released_after_write`, v0.24). A write-back encodes and renders the whole doc, and a Yrs doc makes no cut that would return what it freed. 0: never |
| `store_cache_bytes` (`Config::store`) | 64 MiB | the store's cache: one per opened store, 16 MiB to 1 GiB, set where the store is opened (`DocStore::open_with`); the manager reports its store's |
| `write_quiet_ms` / `write_max_delay_ms` | 1 s / 5 s | write-back after this much quiet, or this long after the first unwritten change |
| `disk_poll_ms` | 3 s | stat backup interval while anyone is present |
| `disk_read_max_bytes` | 64 MiB | larger files are declined unread (`too_large`) |
| `own_write_ttl_ms` | 60 s | how long an own write's (keyed) hash suppresses its echo |
| `claim_default_ms` / `claim_max_ms` | 30 s / 10 min | a claim's TTL when none is asked; the longest (amendment 13) |
| `for_edit_ms` | 30 s | `--for-edit`'s claim without `--ttl` |
| `claims_max` / `claims_per_participant` / `claim_waiters_max` | 256 / 16 / 64 | live claims per doc, per pid per doc; waiters per claim |
| `claim_handoff_ms` | 2 s | a hand-off reservation for the next waiter when a claim with waiters ends (0: off) |
| `note_edit_window_ms` | 60 s | an edit this recent is a heads-up note |
| `note_repeat_ms` / `note_interval_ms` / `note_batch_max` | 60 s / 5 s / 5 | note dedupe window; one batch per reader per doc per interval; notes per batch |
| `activity_max` | 256 | activity rows per doc (memory only) |
| `edit_check_every` | 1,000 | the edit path's runtime check (v0.9.3): one edit in this many is also made through a throwaway replica and the updates compared byte for byte, and the engine's cached texts against a fresh read. A mismatch is never served: `AuditEvent::EditPathMismatch` / `TextCacheMismatch` (metadata only), and the doc takes the replica path (or reads its texts afresh) until reloaded. The same rate samples outside saves: one in this many also computes its change at element identity in full from the engine and compares it with the merge's hunks (`AuditEvent::IdentityMismatch { key, root, change }`; the merge's hunks are kept for the record and blame's provenance map is dropped). 0: never |
| `edit_check_scale_units` | 50,000 | the edit path's check on a large doc (v0.9.7): past this much history (UTF-16 units, the sum of the doc's state vector's clocks: every unit ever inserted, deleted or not), the interval between sampled edits grows in proportion to it, `edit_check_every x history / this` edits and never fewer than `edit_check_every`. A sampled edit is O(history), so this keeps the check's amortised cost per edit about what it is at this size (the default is about the history at version 10,000 in the 32-participant soak); a doc below it is checked one edit in `edit_check_every`. The first sample after a load is placed from the history alone (`edit_check_every` edits in below this; past it at a phase spread over the interval), so the long-run rate does not depend on how often the doc is reloaded. Outside saves keep the fixed rate. 0: a fixed rate |
| `writeback_check_every` | 100 | the file write-back's check (v0.9.7): the disk replica is kept in step with the changes since the last sync instead of reloaded from a full encode; every sync compares its state vector with the doc's (O(clients)), and one in this many also compares its deletions and texts (not the encodings: equal content may be split into blocks differently). A mismatch reloads it: `AuditEvent::DiskReplicaMismatch` (metadata only). 0: never (the state vectors are still compared) |
| `position_check_every` | 1,000 | the engine's position index check (v0.9.7, k2-yrs `k2.3`): one marker lookup in this many also walks the text from its start and compares. A mismatch is never served (the walk's position is used, the text's markers dropped): `AuditEvent::PositionIndexMismatch` (the root and indices only). 0: never |

## Errors (`SessionError`)

Every error below, and every refusal outcome, has a stable id (`MPC-Ennn`; amendment 18):
`docs/ERRORS.md` lists them with the rule each enforces and what to do next.

| Error | Meaning | Exit (`session_exit`) |
|---|---|---|
| `Forbidden { need }` | No right (`Read`, `Edit`, `History`, `Approver`: not the person the change was for; `AuthorOrOwner`: a revert by someone not its author, its person or an owner; `Owner`: breaking a lease, purging). For read, the pid is also removed. | 3 |
| `Held { reason }` | `approvals_backlog`: too many pending on-behalf changes; nothing applied | 2 |
| `RevertTooOld { seq }` | the change is outside the revert window; use `restore --version` | 8 (never retry) |
| `NoSuchChange(n)` | no change (revert) or version (restore, show, diff, name) `n` | 4 |
| `NotJoined { conn }` | The connection isn't in this doc: join again | 2 (or rejoin silently) |
| `Stale { expected, actual }` | `edit(.., if_version)`, `edit_with_options` with `if_version`, or an edit verb's `--if-version` (amendment 14), but the doc moved; nothing applied. Displays as one line, `doc changed since {expected} (now {actual})`, with no doc text | 1 (re-read and retry) |
| `RateLimited { retry_after_ms }` | over the edit rate | 2 |
| `Declined(Declined)` | file can't be live, or live editing is off | 4 or "opens as today" |
| `NotFound` | no doc and no bytes | 4 |
| `PackMismatch` | stored doc belongs to another pack | 4 |
| `EngineMismatch { stored, stored_format, engine, engine_format }` | the stored doc was written by another engine, or another stored-state format, than this build runs; not loaded, nothing changed (v0.10.1). Error id `MPC-E520` `engine_mismatch` | 6 |
| `NativeEngineMissing { stored, stored_format }` | the stored doc is on the native engine, which this build doesn't include: that doc alone is refused (open, delete), nothing of it read or changed; the store and its other docs work. Error id `MPC-E169` `native_engine_missing` | 6 |
| `NativeBetaOff` | a create on the native engine (`OpenOptions::engine`) while `Config::native_beta` is off: nothing read or made; docs already on the native engine still open. Error id `MPC-E167` `native_beta_off` | 2 |
| `BadParticipant` / `BadPosition` / `BadEdit` / `Doc(_)` | bad input; nothing changed | 2 |
| `Doc(DocError::Unaccepted)` | hardening: a client update carries content the kit never uses (subdocuments): refused at ingress, before anything is applied (v0.9.5). Error id `MPC-E152` `unaccepted` (`doc::RESERVED_ERROR_ID_UNACCEPTED`) | 3 |
| `Doc(DocError::Quarantined)` | hardening: a stored doc holds such content: quarantined, never loaded as live (the store-load scan, v0.9.5). Error id `MPC-E518` `quarantined` (`doc::RESERVED_ERROR_ID_QUARANTINED`) | 3 |
| `NoApproval { seq }` | no approval to settle (the change wasn't made on anyone's behalf, or doesn't exist) | 4 |
| `BadApproval` | already settled the other way | 2 |
| `BadPath` | `open_file` / `file_moved`: not a regular file inside the root | 2 |
| `Disk(_)` | reading or writing the file failed; nothing lost, write-back retries | 1 |
| `SaveMismatch { size, file_size }` | tier 0, `record_saved`: the file doesn't hold the ticket's bytes (`file_size: None`: no file); nothing recorded, the file untouched. `MPC-E413` `save_mismatch` | 1 |
| `SaveTicketInvalid` | tier 0, `record_saved`: a host bug, the ticket already recorded, another connection's, or not this doc's; nothing recorded. `MPC-E414` `save_ticket_invalid` | 2 |
| `Store(_)` | store failure; nothing acked. A store error naming something that doesn't exist (`NoDoc`, `NoVersion`, `NoApproval`, `NoBlob`, `NoBlobSpace`, `PurgedVersion`) is **4**; `CurrentVersion` (purge) is 2 | 6 |
| `Pack(_)` | pack bug or damaged codec settings | 1 |
| `Deleted` | the doc was deleted while this session was loaded | 4 |
| `Unloaded` / `Released` / `Broken` | stale handle: open again | retry |
| `Leased` / `NoLease` / `Blob(_)` / `NoBlobStore` | tier 0: see [Tier 0](#tier-0-any-file) | 5 / 2 / 1 (`TooLarge`, `NotFound` 4; `Store(e)` as `Store(e)`) / 4 |
| `BlobRefUnknown { root, key, blob }` | a connection's edit names a blob the doc's space doesn't hold: see [Blob references](#blob-references); nothing applied | 4 |
| `Claimed { id, by, name, lines: (first, last), remaining_ms, note }` | someone else's live claim, or a hand-off reservation held for someone else (an agent's claim or `Respect` edit): nothing applied | 5 (as `Leased`) |
| `NoClaim(Option<ClaimId>)` | no live claim by that id (or, no id: you hold none) | 4 |
| `UnknownElem { root, key, dropped }` | a table's raw keyed cell write (`edit_ops`) names a row or column the table doesn't know: dropped (`dropped`: the drop's change and who ran it, while its record is in the revert window) or never in it; the whole edit is refused, nothing applied. `MPC-E805 no_element`, as the grid verbs' unknown key. A deleted key the table knows stays a hidden write | 4 |
| `ClaimContended { id, waiters, remaining_ms }` | renewing or holding a claim others wait for | 2 |
| `BadClaim(_)` | not your claim, waiting on your own, a zero TTL, too many claims, several and no id | 2 |

`edit_with` returns `EditWithError<E>`: either `Session(SessionError)` or `Compute(E)` (the
tool's own error, e.g. "pattern not found": exit 1).

A conflict is not an error. It is a value (`WriteOutcome::Conflicts`, `UndoOutcome::Conflicts`
/ `Blocked`): exit 1, and nothing is applied. `WriteOutcome::BaseExpired` is exit 8.

## Parity

`k2_mpc_base::parity` proves the parity rule: everything a person can do in an
editor, an agent can do through a verb, with the same effect.

- **`PersonAction`**: one variant per row, 34 rows (`ALL`, `number()`, `describe()`,
  `Display` = `P13`, `tiers()`, `in_tier(t)`, `for_tier(t)`). The last three are tier 0's
  leases (`Lease`, `ReleaseLease`, `BreakLease`); the first 31 are text actions, and those a
  blob doc also has are tagged both (`Open`, `Close`, `ReadAll`, `ViewRange`, `Who`,
  `Rewrite`, `Saved`, `Watch`, `History`, `Restore`, `Rename`, `Blame`, `Export`, `WhyOff`,
  `Purge`, `Approve`, `Pending`). **Not** `#[non_exhaustive]`, on purpose: packs map it with
  an exhaustive `match`, so adding a row breaks every pack's build until it is mapped
  (a `compile_fail` doctest holds that).
- **The verb registry**. `VerbSpec { name, kind: Read | Edit | History, needs:
  [Need], api: [Api], serves: [PersonAction], usage, exits, source: Kit | Pack, tiers:
  [Tier] }` (`applies_to(tier)`; hosts classify verbs from it).
  `runs_through_run_tool()`: whether a host routes it to `run_tool` (a flag per verb, as
  data: `RUN_TOOL_VERBS`, the kit's text tools, plus every pack verb; tests hold it to
  `run_tool` itself, both ways). `alias_of()`: `ALIASES`, verbs that are another name for a
  verb, the same row and binding (`approvals` = `log --pending`, the pending-approvals row,
  host-neutral). Both tiers: `open`,
  `leave`, `cat` (tier 0: the file's bytes), `who`, `write`, `status`, `flush`, `log`,
  `show --version`, `restore`, `version --name`, `mv`, `blame`, `approve`, `decline`,
  `log --pending` and `approvals` (tier 0: by version); tier 0 only: `lease`,
  `lease --renew`, `lease --release`, `lease --break` (owner); every other verb is text.
  `KIT_VERBS` are the kit's (the tools, the session verbs: `open`, `leave`, `who`,
  `follow`, `cursor`, `write`, `undo` / `redo` / `undo --drop` / `undo --partial`,
  `status`, `flush`, `watch`, `tail -f`, `log`, `diff --version`, `show --version`,
  `restore`, `version --name`, `mv`, `approve`, `decline`, `log --pending`, `approvals`, `revert`,
  `blame`, `claim` / `claim --renew` / `claim --release` (the caret row), `activity` (the
  who's-here row), and tier 0's lease verbs).
  `Registry::for_tier(tier)` is the kit's verbs of one tier; `Registry::kit()` is the text
  tier, and `Registry::for_pack(&pack)` adds the pack's `verbs()` to its tier's (refusing a name
  any kit verb has). The tier is `Tier::of_pack(&pack)`: `Grid` for a table pack, **`Keyed`**
  for a pack whose roots are all lists or maps (a deck, a timeline, a scene: its structured
  verbs, listed with the kit's verbs on a doc's presence and records: `open`, `leave`, `who`,
  `status`, `flush`, `log`, `version --name`, `approve`, `decline`, `log --pending`,
  `approvals`; `capabilities` names the tier `keyed`), else `Text`. A pack's registry also holds its own refusals
  (`Registry::errors`, [above](#a-packs-refusals-by-id)).
  A verb's **name is its CLI form**: `verb_form(argv)` gives it (`sed -i`, `undo --partial`,
  `log --pending`...), so a host's command table can be checked against the registry.
- **A pack's list as data**: `ParityRow::live(action, verbs)`, `live_but(action, verbs,
  later)`, `deferred(action, later, until, why)`, `not_applicable(action, shown_by, absent,
  reason)`. A list may name an alias under its row or leave it out; the kit's cases run
  both names.
- **The harness**, `parity::check(pack, rows, &registry, extra_cases) -> Result<Report,
  Vec<Failure>>`, collects every failure:
  1. exactly one row per action **of the registry's tier** (rows for other tiers' actions
     are optional, and checked if present);
  2. the list and the registry agree both ways: a live row's verbs are registered and
     serve it; every registered verb is listed under each action it serves; a deferred or
     N/A row's verbs are **not** registered (when one lands, the row must go live), and a
     deferred row the kit has cases for is stale;
  3. every listed verb has a case, and every case agrees. A `Case` runs twice, on two
     fresh docs (a store, a manager, a file in a temp folder, an observer): the **person
     path** (`Person`: a tab, `via: "tab"`, the session API directly, byte positions,
     Ctrl+Z as `undo_with(Partial)`) and the **agent path** (`Agent`: registered verbs
     only, `Agent::verb(argv, stdin)`; a form missing from the registry fails as
     `MissingVerb`; the reference binding may call only the declared `api` (any verb may
     `join_shared`, the open row); an exit not in `exits` fails, unless it is a session refusal).
     Then it compares the **text, file bytes, key, disk state, changes** (kind, author,
     on behalf of, ± lines, approval), **versions** (reason, name, authors; a
     `BeforeAgent` cut is an agent-only safety net and left out), **approvals**, the
     **actor's roster entry** (name, colour, role, caret line:col, viewing range,
     connections, away), the **exit code** and the **output**.
  The actor has the same pid, name and colour in both worlds; a change by the actor that
  came through another surface than its path's handle fails the case.
- **The kit's cases** are one exhaustive `match` over `PersonAction` (`kit_cases`): 61 cases
  over the 27 rows the kit binds (amendment 13 added `view --for-edit` under the viewing-range
  row, `activity` under the who's-here row, and five claim cases under the caret row; the
  actor's roster entry now compares its claims: `ClaimObs { lines, hold, note, ttl_ms }`);
  empty for annotations (the annotate and mention rows) and purge, which a pack lists as
  deferred. The blame row's person path is what a tab's blame gutter shows (the same
  `Session::blame` call: every line, then the lines in view), its agent path the `blame` verb
  (`-L a,b`); a third case checks both are refused without the history right. A pack adds `Case`s for its own verbs.
  `check_list` runs steps 1–2 and case coverage without opening docs; `run_case` runs one.
  Both refuse a registry of another tier (`Failure::Registry`).
- **Tier 0** (`check_blob(blob_pack, rows, &Registry::for_tier(Tier::Blob), extra)`,
  `check_blob_list`, `run_blob_case`): the same three steps on blob docs. A `BlobCase` runs
  on two fresh blob worlds (`BlobStage`: a store, a blob store with a 64 KiB limit, a file
  `report.pdf`, an observer); the person path is `BlobPerson` (the `BlobSession` API, a tab),
  the agent path `BlobAgent::verb` (registered verbs only). Compared: key, file bytes, disk
  state, current version, every version (without `via`, checked against the path, and the
  keyed blob id), the lease, every approval record (version, state, by), the actor's roster
  entry (`holds_lease`, `region`...), exit and output. `kit_blob_cases` (one exhaustive
  `match`): 31 cases over 16 live rows, 8 of them for the leases (take, held by someone
  else: 5, renew, renew with none: 2, release, not yours: 1, break as owner, break without
  owner: 3) and 4 for the approvals (approve, decline with a later write, approve a write
  made for someone else: 3, `log --pending`). `BlobStage::assistant(pid, person)` joins an
  assistant acting for a person.
- Hunk shapes may differ between the paths (a typed hunk against a verb's minimal diff);
  the observable result may not. Edits are compared as `edit_summary` (version, ± lines,
  the lines touched), undo outcomes as `undo_summary`.

## Parity rows served (`k2-mpc-markdown/docs/PARITY.md`)

| # | Verb | Session API |
|---|---|---|
| P1 | `open` (any verb joins) | `SessionManager::open` + `join` (`Stay::Held`) for `open`; `join_shared` (`UntilIdle`) for one-shot verbs |
| P2 | `leave` / idle | `leave(conn)`; `expire_idle` |
| P3 | `cat [-n]` | `run_tool` (`cat`: `read`'s bytes) |
| P4 | `head`, `tail`, `sed -n`, `view --lines` (`--for-edit`: a short claim too) | `run_tool` (read + viewing range) |
| P5 | `grep` | `run_tool` (`grep`) |
| P6 | `who`, `activity` | `roster` (one entry per pid, with a connection count, claims, last edit); `activity` |
| P7 | `follow` | `roster` (`CursorAt` line:col; an agent's caret is at its last edit) |
| P8 | `cursor --at L:C` / `--select`; `claim`, `claim --renew`, `claim --release`; on a grid also `select`, `pointer` | `set_cursor(At::Line(..))`; readers: `set_view`; `claim` / `renew_claim` / `release_claim`; `set_selection`, `set_pointer` |
| P9 | `insert` | `run_tool` (inside `edit_with`) |
| P10 | `replace` | `run_tool` (inside `edit_with`) |
| P11 | `delete` | `run_tool` (inside `edit_with`) |
| P12 | `replace --old/--new [--all]`, `sed -i` | `run_tool` (inside `edit_with`) |
| P13 | `patch`, `apply`, `append`, `replace-section` | `run_tool` (inside `edit_with`); `replace-section` is the Markdown pack's (`Pack::verbs`) |
| P14 | `write --base V` / `--base live` | `write_base(V)` / `replace_text` |
| P15 | formatting | as the typing, typing-over, deleting, find-and-replace and paste rows (Markdown formatting is text) |
| P16 | `undo`, `redo`, `undo --drop` | `undo` / `redo`, `undo_with` / `redo_with` (`UndoMode::All`, `Partial`, `Drop`; `for_person`) |
| P17 | `status`, `flush` | `status` (`disk`); `flush(conn) -> FlushOutcome { written, hash, disk }` |
| P18 | `watch`, `tail -f` | `join(Stay::Held)` + `subscribe` |
| P19 | `log`, `diff --version`, `show --version` | `log(LogQuery)`, `diff_version`, `show`, `versions` (need history) |
| P20 | `restore`, `version --name` | `restore` (a forward change by the restorer, after a version), `name_version` |
| P21 | `mv` | `SessionManager::rekey` + `Session::file_moved` |
| P22 | `blame [-L a,b]` | `blame(conn, root, lines)` (needs history); tier 0: `BlobSession::blame` |
| P23 | `comment`, `suggest`... | later (the annotation layer) |
| P27 | as the annotate row | later (the annotation layer) |
| P24 | `export [--to as-is]`, `export --version V [--to as-is]` | `file_now` / `file_at` (tier 0: `BlobSession::file_now_to` / `file_at_to`), then `export::ExportRegistry::export` (the kit's target: `as-is`); the person's export and the agent's give the same bytes, doc version and codec flag; `--version` needs history |
| P25 | why live editing is off | `open` → `Declined { code, message }`; `status().declined` |
| P26 | Ctrl+Z (`undo --partial`) | `undo_with(UndoMode::Partial)`; keystrokes grouped by `EditOptions::group` (U3, v0.9.7) |
| P28 | `purge` | later (redaction) |
| P29 | `approve`, `decline` | `set_approval(conn, seq, Approved \| Declined)` (only the person it was made for); tier 0: `BlobSession::set_approval(conn, version, ..)` |
| P30 | `log --pending --on-behalf-of me`, or its alias `approvals --on-behalf-of me`; `--all` for settled ones too | `log(LogQuery::pending().on_behalf_of(pid))`; a tab may use `approvals`; tier 0: `BlobSession::log` (`approval`) / `approvals` |
| P31 | `revert <change>` | `revert(conn, change, partial)` (author, the person, or owner; too old: exit 8) |

## Not in this release

- **Disk, host side and later rows:** watching (the host's), the 24 h grace after a delete
  and the named version of unflushed edits (the host, from `FileMissing { unflushed }`),
  one session per file identity (the host keys by device + inode), hardlinks,
  synced-folder conflict copies, the git branch-switch rule.
- **Wire:** the socket, Yjs sync and awareness, each socket being a `join` connection.
  This needs the strict decoder.
- **The rest:** `write --base --partial`; the `spec_undo::model`
  oracle and trace test.
- **Agent presence, host side:** `claim --wait [--timeout]` and an auto-wait under
  `Respect` (the host, on `register_waiter` and `ClaimEnded`); rendering notes and
  `--presence json`; gutter marks for agents' views and claims in tabs. Claims and notes on
  tier-0 blob docs.
- **Erasure, later rows:** a `purged` event to subscribers (`ChangeEvent` is a
  struct, so the host relays `AuditEvent::Purged` for now) and the `purged` frame;
  the 30-day lifetime of an orphaned doc's data; backups; held
  refused client ops (not on the wire yet); annotations (not built); participant erasure on
  blob docs.
- **Blame, later:** blame of a version (`blame --version V`, with `[erased]`
  spans); blame through the wire (a Yjs client's own updates must record their clock spans
  too when the wire lands); char-level blame export at the native migration.
- **After the history verbs:** `diff
  --version` from the **disk** (the host reads the file and uses the `diff` tool); thinning
  change summaries (kept for the doc's life today); retention for docs that are never loaded
  again (it runs on `tick` for loaded ones); Ctrl+Z with unacked ops. Person grouping
  is in v0.9.7 (`EditOptions::group`).

## Tier 0: any file

Every file type gets presence, a lease, versions and restore on day one, with **no type
pack**: images, PDFs, office files, binaries. A **blob doc** is a pointer to a blob; its
versions are the pointer's history. Blobs are never CRDT values (`PRIMITIVES.md`).

| Type | Who provides it | What it is |
|---|---|---|
| `blob::BlobStore` | kit, opened by the host | content-addressed bytes: `BlobStore::open(Arc<DocStore>, dir, BlobConfig, clock)` |
| `BlobPack` | file type (optional) | `can_merge`, `merge3_bytes(base, ours, theirs)`, `conflict_copy_name`; all defaulted |
| `AnyFile` | kit | tier 0 for any file: no merge, the default conflict-copy name |
| `BlobSession` | kit | one per loaded blob doc (`Arc`, `Send + Sync`) |

The host gives the manager a blob store once: `SessionManager::new(..).with_blob_store(blobs)`.
Then `open_blob_file(Arc::new(AnyFile), &key, path, root)` (path rules as `open_file`), or
`open_blob(pack, &key, Option<&mut dyn Read>)` for a doc without a file. A text doc and a blob
doc never open as each other (`PackMismatch`; blob docs are stored with pack `kit:blob`).

### The blob store

- **Where the bytes live:** files under a folder the host chooses
  (`<dir>/<space no>/<xx>/<64 hex>`), **not in redb**: a 1 GB video in the store would bloat
  its file, compactions and every backup. Only the **index** is in the `DocStore` (each
  blob's size and reference count, the per-space key, blob docs' versions and sync state), so
  a version and the reference it takes on its blob commit in one transaction. Keep the folder
  on the store's volume and back them up together.
- **Keyed addresses:** a blob's id is `HMAC-SHA256(space key, bytes)`, with a random 32-byte
  key per `DocKey::space`, kept in the store. Equal files in two spaces get unrelated ids (no
  cross-space equality), and a small file can't be brute-forced from its id.
  `purge_space_key(space)` destroys the key and every blob stored under it; the same bytes
  stored again get a new, unrelated id. (HMAC-SHA256, not HMAC-BLAKE3: std only, on the kit's
  FIPS-checked SHA-256; the record carries an algorithm byte.)
- **Verified reads:** `BlobReader` recomputes the HMAC and checks the length as it streams;
  the read that reaches the end fails (`InvalidData`) on a mismatch, and every later read
  fails too. A host forwarding a stream must treat only a clean end as success. The kit's own
  copies (write-back, conflict copies) go to a temp file renamed only after a verified end,
  and `read_to_vec` returns only verified bytes, so a damaged blob is never served or
  written.
- **Streaming:** `put(space, &mut dyn Read)`, `id_of`, `reader`, `copy_to` use 64 KiB
  buffers. A 50 MB file imports, reads, and is replaced and written back in under 100 KB of
  heap (`tests/tier0_large.rs`).
- **References and GC:** blob-doc versions hold references, a doc holds one on each blob its
  values name ([Blob references](#blob-references)), and `retain`/`release` are for a pack's
  other uses. `gc()` removes a blob only after it has been unreferenced for
  `BlobConfig::gc_grace_ms` (1 h, host clock), so a writer's upload is never collected before
  it commits; it also sweeps files without an index row (a crash between storing and
  indexing) and purged spaces' folders. `BlobConfig::max_blob_bytes` (4 GiB) caps a blob.
  A removal **at once** (a purge's released blobs, a replaced carrier) never takes a blob a
  put is still **waiting** to reference: a put waits until its writer has taken its reference
  (the kit's own writers settle it) or the grace has run out, so a writer never finds the
  bytes it just put gone when it references them (no `NoBlob`); a waiting blob stays and a
  purge reports it as `NotReached::SharedBlobs`.
- `stats()` (and `PoolStats::blob_count`, `blob_bytes`, `blob_unreferenced_bytes`).

### Chunked versions

`BlobConfig::chunked_versions` (default **off**) stores a tier-0 version of
`BlobConfig::chunk_min_bytes` (default 1 MiB) or more as **chunks**, so a small edit of a large
file stores the few chunks it changed instead of the whole file again
(`docs/design/version-storage-r2.md`). Smaller versions, a host's named blobs and blobs held
by `retain` stay whole-file blobs. Off, nothing changes: no new table, no stamp. The versions
chunked are a blob doc's: a write (`write`, `write_with`, `write_bytes`), a save recorded with
`expect_save`/`record_saved`, an outside save taken in, a pack's merge, a restore, and the
first version of an import. A live doc's carrier stays a whole-file blob.

- **The cut.** A gear rolling hash with a minimum, an average and a maximum size: 16, 64 and
  256 KiB for a doc whose first chunked version is under 64 MiB, 64 KiB, 256 KiB and 1 MiB
  from 64 MiB. The sizes are fixed per doc at its first chunked version. The cut depends on
  the bytes only, so an edit moves the cuts near it only.
- **Cut hints.** A tier-0 pack may give **allowed cut points** from the file's own structure:
  `BlobPack::chunk_hints(bytes) -> Vec<u64>` (default none), such as a zip's member
  boundaries read from its central directory (the kit doesn't parse zips), asked only for a
  version of at most `BlobPack::chunk_hints_up_to()` bytes (default 0: never), which the kit
  reads into memory for it, possibly with the session locked. The kit checks the offsets (one
  outside the file, or out of order, and all are ignored, counted in
  `BlobStats::chunk_hints_ignored`), merges those closer than the chunk minimum (the first of a
  run kept), caps their number at the file's length over the minimum, and cuts by content
  between them: the chunker's own cut, restarted at each hint. A hint is an allowed cut point,
  never a required one: a span longer than the maximum is still cut at the maximum, and
  content cuts still happen inside spans, so a zip of 100,000 tiny members never makes
  100,000 chunks. The hook is **pure** (the offsets depend on the bytes only), so the cut still
  depends only on the version's bytes; a manifest says nothing of hints, and a version cut at
  hints reads through any pack. With member boundaries as cut points, a change inside one
  member of a zip leaves the other members' chunks shared.
- **Ids.** A version's file id stays `HMAC-SHA256(space key, whole file)`: versions, conflict
  copies, `file_at` and host cache keys name it as before. A chunk's id is
  `HMAC-SHA256(doc chunk key, chunk)`, under a random key per doc. Chunks are shared within
  one doc only.
- **The layout.** A version is a **manifest** (its chunk ids and lengths, in order; that list
  is itself cut and stored as chunks of the doc) and its chunks, which live in **segment
  files**: `<blob dir>/segments/<space no>/<doc>/<n>.seg`, named by a counter per doc, never
  by a hash. A chunk's location (segment, offset, length) is in its chunk row only. Four
  tables, per doc, created by the store's first chunked version: `doc_chunk_keys`,
  `doc_chunks`, `doc_manifests` (counted by the versions naming it) and `doc_segments`
  (everything a segment file holds, a copy no chunk row points at included); a fifth,
  `doc_removals` (the removal list), comes with the first compaction.
- **A write** takes the doc's internal lock (never the person's lease, and only tried: a
  writer that finds it busy stores a whole-file version, counted in
  `BlobStats::chunked_busy_fallbacks`, in memory since the blob store's open), marks every chunk id it names and
  its segment's file name **waiting**, writes the chunks it may not reuse to **one** new
  segment (temp file, synced, renamed into place, its folder synced; a folder it makes has its
  parent synced), and commits the manifest, the chunk rows, the segment row and the version
  in **one** transaction. It **fails closed**: a chunk it reuses whose row is gone by then
  refuses the whole write (`StoreError::ChunkGone`, `MPC-E501`, exit 6; write again), and
  nothing is half-referenced. The marks and the lock are released after the commit or the
  refusal.
- **The cheap path** comes from the writing connection's rights, checked at each write, never
  assumed. A write reuses (counts, writing no byte) only the chunks of the versions its writer
  may read: with the **history** right, every version of the doc (so a restore of a large
  version writes no second copy); without it, the doc's **current** version (a write's base
  must be the current version anyway: any other is refused as stale before a byte is
  stored). A write the kit makes for no connection (an outside save taken in, a pack's merge)
  reuses the current version's. The session works the set out from the rights `Host::rights`
  gives at that write (`recheck_rights` refreshes them too), so a connection that loses the
  history right writes narrow from its next write; the blob store only refuses the cheap path
  for every chunk outside the set it was given.
- **What a writer without history can't learn.** Every chunk outside its set gets the work of
  new content, even one the doc's history holds: written to the write's segment, synced with
  it, listed in the segment's row (a copy no chunk row points at, reclaimed by a later
  compaction), its row written in the same transaction. A write whose whole file equals an
  older version's does the same work, then raises that version's manifest's count: the commit
  writes every chunk row and the manifest either way. A write never starts a compaction. So a
  write's work, its reply (`BlobWriteResult`), the doc's status and the host's events are the
  same whether its bytes were new or only in the history. No reply, size or usage figure says
  what a write newly stored; `BlobStore::stats` is the host's (show it to owners only). One
  difference at whole-file grain remains, as before chunking: a version whose bytes equal an
  older one's skips its structure index build, a large timing difference, and a whole file is
  hard to guess. A write's wall time for a history-only chunk against a brand-new one is
  published, not asserted: `docs/evidence/chunked-write-timing.md` (`tests/chunked_timing.rs`,
  ignored by default, run in a release build).
- **`gc` and opens.** `gc` removes a segment file no row names unless a write is waiting on
  it; `BlobStore::open` removes every one (nothing waits after a restart) and the temp files.
  `purge_space_key` removes the space's segments with its rows.
- **Reads** (`BlobStore::reader_of`, `read_to_vec_of`, `copy_to_of`, by the doc's id: the
  kit's own readers use them; `reader` stays for whole-file blobs): the manifest and chunk rows
  are read in one transaction, and every segment file the version needs is opened before its
  first byte streams, so a file unlinked under the read stays readable (a segment missing at
  that point means the rows are read again, once). A thread reads ahead into a bounded
  queue. Each chunk is checked against its id before its bytes are handed out, and the whole
  file against its id at the end: a damaged segment fails the read, never with a wrong byte
  first.
- **Retention** (`DocStore::delete_blob_version`) lowers the manifest's count; at none the
  manifest goes and each of its chunks loses one reference, a chunk at none its row (its
  bytes stay, a range no row names, until a compaction). **A chunk a write waits on keeps
  its row** at no references: retention holds the blob store's lock across its transaction
  and reads the writes' marks there, and a write looks at a chunk's row only after marking
  it, so a save never fails because retention ran beside it; the write's commit counts the
  row, or `gc` removes it once nothing waits on it. Retention never compacts: the dropped
  chunks' bytes stay in their segments as **dead ranges** (entries of a segment's list no
  chunk row points at) until `gc` or the next purge compacts them.
- **Compaction** takes a segment, writes a new one holding its kept chunks only (each checked
  against its id; a temp file, synced, its name marked waiting from before its rename to its
  commit so `gc` leaves it, renamed into place, its folder synced), and in one transaction
  points the kept chunks' rows at it, writes its list, drops the old segment's row and puts
  the old file on the **removal list** (`doc_removals`); a segment with nothing kept is just
  removed. It runs under the doc's internal lock only: a purge's, and `gc`'s for a segment
  less than half live (a doc whose lock is busy waits for the next `gc`). A write never
  starts one. After the commit the kit deletes the listed files and clears them from the
  list in its own transaction; **every open finishes a list it finds** (`BlobStore::open`,
  before any session), and an entry whose file can't be deleted (an open file on some
  systems) stays for the next try (`gc` retries it).
- **A purge** (`BlobSession::purge`, and a live doc's tier-0 history) of chunked versions
  takes the doc's internal lock before the session's, so it waits for a write between its
  marks and its commit, and that write never finds a chunk it reuses gone. In one
  transaction it redacts the versions, drops each one's reference on its manifest (at none
  the manifest and the rows of the chunks only it held go: their ids are digests of the
  content) and **compacts every segment of the doc holding a purged chunk or any other dead
  range**: when the purge ends, every byte of every segment of the doc belongs to a kept
  chunk, duplicate copies and the dead ranges retention left included. The doc changing
  between the purge's plan and its commit means it plans again. After the commit come the
  removal list and a **sweep of the doc's segment folder** (a segment no row names and a
  temp file go), then the store file's rewrite, which copies the chunk tables without the
  erased rows (the commit asks for that rewrite at the next open too, so a stop between the
  commit and the rewrite leaves no purged byte past the next open). **Shared**
  (`NotReached::SharedBlobs`) is reported only when another version still names the whole
  manifest (the same bytes); chunks shared with kept versions are the normal case and are
  not "not reached". A chunk row's `since` is reset whenever a version takes a reference to
  it. With no blob store open, a purge of a chunked version is refused before anything
  changes (`StoreError::ChunkedPurge`, `MPC-E501`).
- **Reads beside a compaction**: a reader opens every segment it needs before its first byte
  (an open file stays readable after its unlink); one whose rows a compaction moved before
  its opens finds a segment gone and takes the rows again, once.
- A **doc delete** erases its chunk rows (its chunk key with them) with its other rows, then
  its segment folder; a **space delete** (`SessionManager::delete_space`) removes each of its
  docs' segment folders in the same step, once its transaction commits.
- **The stamp.** The transaction that writes a store's first chunked version stamps it
  **format 8** with the `chunked` feature, never lowered. Kits up to v0.18.0 refuse a
  format-8 store at open, so **turn chunked versions on only once the release a host would
  roll back to reads format 8**: one chunked version and the older release can't open the
  store at all.
- **Rechunk** (`BlobStore::rechunk(space, doc) -> Result<RechunkReport, RechunkError>`): a
  host's maintenance call that converts a doc's existing whole-file versions to chunked ones;
  nothing converts on its own, and a whole-file version keeps reading as before. Each distinct
  whole file of the doc at or over `chunk_min_bytes` is read back (verified), written as a
  chunked write is (the doc's internal lock, waiting marks, one segment) and committed in its
  own transaction, in which every version naming those bytes moves its reference from the
  whole-file blob to the manifest; file ids don't change. **The whole-file blob it dropped is
  removed at once**, not after the `gc` grace, when nothing else references it (another doc
  of the space with the same bytes keeps it) and no put waits on it. Versions under the minimum
  stay whole, purged ones are skipped, and the first conversion stamps the store as any
  chunked version does. Its cheap set is a kit write's for no connection (the current
  version), plus the versions it has converted already, so consecutive versions share chunks;
  that opens no guess of history: the chunks reused are those of versions the doc already
  holds, just written by this call, and the caller is the host, which may read every version
  anyway (nothing it reports reaches a connection). It never waits on a write: a version
  whose doc lock a write holds is skipped and counted in `RechunkReport::busy`. A stop at any
  step leaves each version whole, as a whole file before the commit or chunked after it (its
  old blob then at no references, for `gc` or the next rechunk); nothing is half-referenced.
  Refused with `RechunkError::ChunkingOff` when `chunked_versions` is off, changing nothing.
  It cuts by content only (a pack's hints don't reach the blob store). No way back yet
  (rebuilding whole files is a later maintenance call); the stamp stays.
- **The structure index** of a chunked version builds and reads as a whole-file version's: the
  manifest row stands in for the blob row. A version's index row (keyed by its file id, so
  shared by equal bytes) lives while a blob row or a manifest of its bytes does, and goes in
  the transaction that drops the last of them (retention, a purge, a doc delete, the removal
  of a whole-file blob by `gc` or a rechunk).

### Host cache keys

A host that keeps its own copies of a space's content (rendered previews, thumbnails, a
search cache) can encrypt them at rest under a key the kit derives from the space's key. When
the space key is destroyed, those copies can't be read any more, without the host having to
find every one of them first.

- **`BlobStore::host_cache_key(space, label) -> Result<HostCacheKey, BlobError>`**: the key for
  sealing new entries. `label` is the host's name for the use and its version, e.g.
  `b"host-cache/previews/v1"`. It comes from the space's current key, which is made if the
  space has none yet (as a blob put makes it).
- **`BlobStore::host_cache_key_at(space, label, generation) -> Result<HostCacheKey,
  BlobError>`**: the key for opening entries sealed under `generation`. It never makes a key.
- **`HostCacheKey`** has `generation()` and `secret_bytes()` (32 bytes, for the host's own
  cipher: the kit has none). Its `Debug` prints the generation only.

**What holds.**
- The same space and label give the same key every time, across restarts. Another label or
  another space gives an unrelated key.
- The kit never stores a derived key: it derives one on each call.
- **Generations.** A space key has a generation number that is never reused. Record it beside
  what you seal (it isn't secret). `purge_space_key` ends a generation: from then on
  `host_cache_key_at` with it refuses **`MPC-E603 cache_key_destroyed`** (exit 4), also after
  the space gets a new key and after a restart. The refusal's next step: drop that cache.
  `host_cache_key` then gives the new generation's key, which is unrelated to the old one.
- `purge_space_key` now always rewrites the store file, so the destroyed key's bytes leave it
  (before, it rewrote only when structure-index rows were removed).

**How it is derived.** HKDF-SHA256 (RFC 5869) on the kit's own SHA-256: extract with the
public salt `k2-mpc-base/host-cache/v1` and the space key as the input key material, then
expand one block with the space's name and the label, each prefixed with its length. The
space key goes in as the extract's message, never as an HMAC key, because `HMAC(space key,
bytes)` is a blob's id, which any writer gets back for bytes of their choosing.

**What it doesn't cover.** The space key sits in the store file unencrypted, as it always
has, so the derived key protects a cache only as well as the store file is protected. The
kit doesn't hold the cache, so it can't delete it: when a purge returns, the host drops the
space's caches. A host that misses that finds out on its next open (`MPC-E603`). A key handed
out before the purge stays in the host's memory until the host drops it.

### Versions

Each `BlobVersion` records `{ blob, size, mtime_ms, at_ms, author, author_name, via,
on_behalf_of, reason, name, restored_from, conflict_copy }`. The current pointer is the latest
version (`status().current`). Reasons: `Import`, `Write`, `External`, `Restore`, `Merged`.

- `versions(conn)`, `read_version(conn, v)` need history.
- `log(conn)` (needs history, the `log` verb on a blob doc): one `BlobLogEntry` per version,
  **oldest first**: `{ id, kind, of, author, author_name, via, at_ms, on_behalf_of, name,
  redacted, size, mtime_ms, conflict_copy }` (names as the text log's `ChangeInfo` /
  `VersionInfo`). `BlobLogKind`: `Import`, `Write`, `Restore` (`of` = the version restored),
  `External`, `ConflictKept` (an outside save that conflicted; what it replaced is the
  previous version and the conflict copy), `Merged` (tier 0.5; the save is the entry
  before). Built from the stored versions: a conflict whose copy couldn't be written logs
  as `External`. `on_behalf_of` is what the version recorded.
- `restore(conn, v)` needs edit and history: a **new** version pointing at v's blob,
  attributed to the caller (`Restore`, `restored_from: v`). History is never rewritten. The
  lease rule applies; no base (deliberate, like `--base live`).
- `name_version(conn, v, name)` needs edit. Retention reuses the store's rule:
  `DocStore::delete_blob_version` refuses a named version (`NamedVersion`) and the current one
  (`CurrentVersion`), and releases the blob's reference. Nothing deletes versions on its own.

### On-behalf writes and approvals (amendment 11)

The text doc's rules ([On-behalf edits and approvals](#on-behalf-edits-and-approvals-k-id-10-k-id-11)),
with the version in place of the change:

- A `write` or `restore` by a participant with `on_behalf_of` applies **at once**, like any
  write (never held), and the store records `Approval { state: Pending, by: None, at_ms:
  None, author: agent, on_behalf_of: person }` for that version **in the same transaction**
  (table `blob_approvals`, keyed `(doc, version)`). Equal bytes record no version and no
  approval. Versions the kit makes (import, outside saves, merges) never have one.
- `set_approval(conn, version, Approved | Declined) -> BlobApproval`: needs read; only the
  connection's pid **equal to that version's `on_behalf_of`**; anyone else (the agent, other
  people, owners) gets `Forbidden { need: Approver }` and `AuditEvent::Refused { action:
  Approve, need: Approver }`. `Pending` as a target, or the other state once settled, is
  `BadApproval`; settling it again the same way returns the record unchanged (no event); a
  version without one is `NoApproval { seq: version }` (exit 4). It emits
  `AuditEvent::Approval { key, seq: version, pid, state }`. The lease doesn't apply.
- **Decline keeps history** (tier 0): the version stays; blobs have no
  `revert`, so `BlobApproval { version, approval, restore_to, later }` says how to reverse it:
  `restore_to` is the version before it (`None` if that one was purged) and `later` the
  versions written after it, which a `restore --version restore_to` would also replace as the
  current content (blobs don't merge; they stay versions). The kit never restores on its own.
- `approval(conn, version)` and `approvals(conn)` (the tab's "waiting for me" list: the
  `Pending` ones for my pid) need read; the agent and the person see their own records,
  everything else needs history. `log` entries carry `approval`, `blame` the current
  version's; `who` shows "agent for person" (`participant.on_behalf_of`), as for text.

### Presence

The same presence code as text sessions (`session/presence.rs`): one roster entry per pid,
connections, holds, away, idle expiry, rights asked on every call, `kick`, `recheck_rights`.
There are no carets. `set_region(conn, Option<String>)` (needs read) sets an opaque view
region such as `"page 3"` (at most 256 bytes), shown as `RosterEntry::region`. The lease
holder has `holds_lease` and shows as an editor. Alone, the roster lists only you.
`join` returns `client: 0` (a blob doc has no CRDT clients).

### The lease

| Call | Rights | What it does |
|---|---|---|
| `acquire_lease(conn, ttl)` | edit | take it, or extend it if your pid holds it. `ttl` defaults to `lease_default_ms` (5 min), capped at `lease_max_ms` (1 h) |
| `renew_lease(conn, ttl)` | edit | extend your lease; `NoLease` when nobody holds it |
| `release_lease(conn)` | read | release yours; false if you don't hold it |
| `break_lease(conn)` | **owner** | break whoever's (audited `LeaseBroken { by, holder }`); returns it |
| `lease()` | none | the lease now (metadata, also in `status()`) |

- **One holder at a time**, a pid: any of its connections may write, renew or release. It
  survives `leave` (a CLI agent leases in one call and writes in the next) and keeps the
  session loaded; it ends on expiry (host clock: checked on every call and on `tick`,
  `LeaseEnded { how: Expired }`, `TickReport::leases_expired`), release, a break, or when the
  holder is kicked or loses read.
- Someone else holding it gives **`SessionError::Leased { holder, name, expires_ms }`**:
  suggested **exit 5** (`leased`), printing the holder and expiry. **Leases never block
  reads.**
- `Rights::owner` is new and never implied (`Rights::full().with_owner(true)`); the host
  decides who owns a doc.
- Leases live in memory, like presence: a restart drops them.

### Writing

`write(conn, &mut dyn Read, base)` / `write_bytes(conn, &[u8], base)`, needs edit:

1. **The lease:** someone else holding it gives `Leased`, nothing written. With no lease held,
   the write takes one for its own length (`auto`, at most `lease_auto_ms`, 2 min), so a
   second writer is told at once instead of after uploading; it is released when the write
   ends.
2. **A current base:** `base` must be the current version, else **`Stale { expected: base,
   actual }`** (exit 1: re-read and retry). Checked before the upload and again at commit.
   Never last-writer-wins.
3. The upload streams into the blob store **without the session lock** (presence calls go
   on). The new version is durable before the call returns. Equal bytes record nothing
   (`changed: false`).
4. Write-back to the file: atomic (disk sync's helper, streaming from the verified blob), the write
   in flight recorded before the rename so a crash is recognised on the next open, the file's
   stat recorded after. As a live doc's, it never makes the file and never writes over another
   program's file put in its place ("Write-back", step 3: gone part-way, the state is `Missing`;
   another file there, it is left and taken in by the next check). A failed write-back leaves
   the version recorded and the disk `Dirty`;
   `tick` retries. Returns `BlobWriteResult { version, blob, size, changed, written }`.

### Recording a save the host made

A host that writes the file itself (its own guarded temp write and rename) records the save
in two steps, so its own watcher firing between the rename and the record is harmless. The
kit **never writes the file** here.

1. **`expect_save(conn, base, &[u8]) -> SaveTicket`**, before the host writes. It checks
   what a write checks: edit rights; the lease (someone else's gives `Leased`; with none
   held, the ticket takes one for its own length, `auto`, so nobody else writes, restores or
   takes a ticket meanwhile); a current `base` (else `Stale`). It stores the bytes in the
   blob store and opens the ticket. A doc with no file gives `BadPath`.
2. The host writes and renames.
3. **`record_saved(conn, ticket) -> BlobWriteResult`** commits. It takes `conn` too: the
   ticket is that connection's, and edit rights are asked again, as a write asks again at
   commit. The kit hashes the file (no stat shortcut) and records only if it holds exactly
   the ticket's bytes, as a version by the participant: pid, name, `via`, `on_behalf_of`
   (an assistant's save on someone's behalf records a `Pending` approval in the same
   transaction), reason `Write`, the file's mtime. The file's sync state commits with it, and
   the bytes join the kit's recent own writes, as a write-back's do, so an app saving them
   again later (a stale buffer) is an echo (`OwnWrite`) exactly as after a write. Bytes equal
   to the current version's record nothing (`changed: false`); `written` is always false.
   The ticket's own lease ends.

**While a ticket is open**, a `file_changed`, `check_disk` or `tick` that finds the file
holding **exactly** the ticket's bytes waits for it (`Unchanged`, nothing recorded); other
bytes are an outside save as always (a conflict, since the ticket holds the lease). The kit's
own write-back waits too, so it never writes over the host's save; `tick` retries it after.

**The ticket** (`SaveTicket`) is opaque: an id unique in the process, the doc and the load
of the doc that issued it, and `expires_ms()`. Its rules:

- **One per doc.** Someone else can't take one while it is open (the lease rule: `Leased`).
  The same participant's new ticket replaces it.
- **It ends** when recorded or refused, when replaced, after `Config::save_ticket_ms` (30 s,
  host clock), and on unload (tickets are in memory only). A ticket that ends unrecorded
  stops holding its bytes back: if the host wrote them, they come in as an outside save
  (`kit:external`) at the next look at the file: `file_changed`, or `tick`'s stat poll
  (every `disk_poll_ms` while anyone is in the doc), or the next open after an unload.
  Nothing is lost; the save just isn't attributed to the person.
- **Its connection:** a ticket is the connection's that asked for it. If that connection
  leaves, the ticket can't be recorded (`NotJoined`) and lapses at its expiry.
- **The base moving** while it is open (an outside save of other bytes taken in, or another
  connection of the same participant writing) makes `record_saved` `Stale`.

**A good ticket that recorded nothing is information, not an error.** `record_saved`
returns `Ok` with `changed: false` and `BlobWriteResult::not_recorded` saying why
(`NotRecorded`, non-exhaustive): `Lapsed` (open past `save_ticket_ms`), `Replaced` (the same
participant took a newer one), `Reloaded` (the ticket is from an earlier load of the doc: it
unloaded, or the process restarted). The file's bytes come in as an outside save; a host may
show "saved, not credited". `not_recorded` is `None` on every other result.

How the kit tells these apart: each load of a doc has its own value, carried by its tickets
(from the wall clock and a counter, so it differs across loads and processes in practice);
a ticket from another load of the same doc reads as `Reloaded`, whatever happened to it
before. Within a load, the doc remembers how its last `SAVE_TICKETS_KEPT` (1,024) ended
tickets ended; one that ended longer ago than that reads as invalid.

| Refusal at `record_saved` | Meaning | Exit |
|---|---|---|
| `SaveTicketInvalid` (`MPC-E414` `save_ticket_invalid`) | a host bug: the ticket was already recorded (or refused), is another connection's, or isn't this doc's (or is too old to be remembered). An open ticket stays its own connection's | 2 |
| `Stale { expected, actual }` | the doc moved past the ticket's base | 1 |
| `SaveMismatch { size, file_size }` (`MPC-E413` `save_mismatch`) | the file doesn't hold the ticket's bytes (`file_size: None`: no file) | 1 |
| `Forbidden { need: Edit }` | the connection lost edit rights since the ticket | 3 |

Each records nothing. `Stale`, `SaveMismatch` and `Forbidden` end the ticket.
If `expect_save` refuses (a lease, a stale base),
the host shouldn't write; if it writes anyway, its bytes come in as an outside save.

### Disk: outside saves, conflicts, merges

As for text docs, the kit reads and writes the file but never watches: the host calls
`file_changed()`, and `tick()` runs the stat backup (`disk_poll_ms`). The file is hashed only
when its size, mtime or inode changed (the synced stat is stored, so reopening an unchanged
1 GB file doesn't re-hash it).

- The file holds the current version, or what the kit last synced → `Unchanged`.
- It holds an older write of the kit's made since the last outside save (an app saving a
  stale buffer, a late echo; the last 8, in memory) → `OwnWrite`, reported as
  `AuditEvent::EchoSuppressed`; the next write-back puts the current version back. Each
  outside save taken in forgets them (v0.9.5).
- Otherwise it is an **outside save**: the file is stored as a version by `kit:external`
  (`via: "disk"`, `External`, the file's mtime) → `Ingested { version }`,
  `AuditEvent::ExternalEdit { seq: version }`.
- **Desktop apps ignore leases.** An outside save is a **conflict** when it lands while
  anyone holds the lease, while the doc has a version the file doesn't have yet (a
  write-back pending or failed), or when the file holds a version **the kit wrote** (a
  participant's write, a restore, a merge, or a first version made from bytes): an app that
  opened the file before that write can't be told from one that opened it after, so its save
  never replaces the kit's write silently. "The kit wrote it" is read from the current
  version's stored reason and `via` (anything but `External`, or an `Import` read from the
  file), so a restart between the write and the save changes nothing. A save of exactly the
  file's content is still nothing, and a save over an outside save (or over the first version
  read from the file) is still a plain new version. Then:
  - **tier 0.5:** (not over a kit write with no lease held: the base would be the kit's own
    version, and a merge from it would take the save whole) if the pack `can_merge()` and base, ours and theirs are each at most
    `blob_merge_max_bytes` (32 MiB), `merge3_bytes(base, ours, theirs)` is asked. `Merged(b)`
    records the save (`External`) and the merge (`Merged`, by `kit:merge`), writes the merge
    back, and returns `DiskCheck::Merged { version }` (`AuditEvent::BlobMerged`);
  - **tier 0 (no merge, or `Conflict`/`Unsupported`):** **the save stays current**, and what
    it replaced stays a version **and** is written to a **conflict copy**:
    `name (conflict <who> YYYY-MM-DD HHMMSS).ext` (UTC, host clock; `who` is the replaced
    version's author name, or the lease holder's when the kit wrote it; never over an existing
    file: ` 2`, ` 3`... is added; `Host::conflict_copy_name` may rename it, then
    `BlobPack::conflict_copy_name`: the first usable name wins, and a name that is empty,
    `.`, `..` or has a path separator is passed over). It goes in
    the folder `Host::conflict_dir(real file path)` returns (the kit creates it; a host keeps
    it out of version control), or beside the file when that is `None` (the default). The
    copy is recorded on the save's version (`conflict_copy`) as its **path relative to the
    file's folder**: a plain file name when beside it (as every copy written by v0.3.x and
    earlier is), so old records still resolve. If the folder can't be made, no copy is
    written (`copy: None`, a `DiskError`); the content is a version either way. Returns
    `DiskCheck::Conflict { version, kept, copy }` and emits `AuditEvent::BlobConflict
    { current, kept, copy, lease_holder }`: tell both the lease holder and the person.
    The holder's next write names the old base and gets `Stale`.
  - **Why the save wins:** the person just saved it and their app shows it; putting the
    session's version back would overwrite the file under their app, which would save
    again. Nothing is lost either way: both are versions, and the session's is also a file
    (the conflict copy). If even the copy can't be written (a read-only folder), the version is
    still kept (`copy: None`, `DiskError` event).
- A file over `max_blob_bytes` is declined (`FileDeclined { code: "too_large" }`); writes
  are refused until it shrinks. A missing file stops write-back (`Missing`), as for text.

`flush(conn)` writes the current version now (`FlushOutcome::hash` is the blob id).
`file_moved`, `file_path`, `check_disk` work as for text docs. A blob doc can't be
`rekey`ed to another space (its blobs are keyed by space).

### Status, config and errors

`status()` → `BlobStatus { key, version, current, participants, connections, lease, disk,
conflict_copies }`: `conflict_copies` lists the recorded copies that exist now as regular
files (`ConflictCopy { path, version, kept, at_ms }`: the save that made it, the version it
holds), oldest first; `conflict_copies(conn)` (history) gives their paths.

**Conflict-copy cleanup**: on `tick` (at most every `history_tick_ms`), a recorded
copy older than `conflict_copy_keep_ms` (30 days) is deleted when it is still a regular file
holding exactly its version's bytes (compared by keyed id). Never deleted: a file the kit
didn't record, a copy a person edited (remembered by its stat, not re-hashed until it
changes; edited back to the version's bytes it is the kit's again), a symlink, a copy whose
version (the content or the save) is named, a copy of a purged version. Removals are
reported in `TickReport::conflict_copies_removed`. Versions are never touched. It runs for
loaded blob docs only (as text retention does).

| `Config` field | Default | Effect |
|---|---|---|
| `lease_default_ms` / `lease_max_ms` | 5 min / 1 h | lease length when not given / the cap |
| `lease_auto_ms` | 2 min | a write's own lease, if the writer dies mid-upload |
| `save_ticket_ms` | 30 s | how long a host's save ticket (`expect_save`) stays open, and its own lease |
| `blob_merge_max_bytes` | 32 MiB | tier-0.5 merges are tried only below this |
| `conflict_copy_keep_ms` | 30 days | conflict copies older than this are cleaned up on `tick` |

| Error | Meaning | Suggested exit |
|---|---|---|
| `Leased { holder, name, expires_ms }` | someone else holds the lease; nothing written | **5** |
| `Stale { expected, actual }` | `write` from an old base; nothing written | 1 |
| `SaveMismatch { size, file_size }` | `record_saved`: the file doesn't hold the ticket's bytes; nothing recorded | 1 |
| `SaveTicketInvalid` | `record_saved`: the ticket already recorded, another connection's, or not this doc's | 2 |
| `NoLease` | renewing when nobody holds it | 2 |
| `Forbidden { need: Owner }` | breaking a lease without `Rights::owner` | 3 |
| `Blob(BlobError)` | `TooLarge`, `NotFound` (4); `Store(e)` as `Store(e)` (4 for a missing thing, else 6); `Damaged`/`Io` (1) | 1, 4 or 6 |
| `NoBlobStore` | the host gave the manager no blob store | 4 |

**Proposed for the host:** a "lease requested, waiting for the holder" state (a card) is the
host's, not the kit's; the kit only ever says `Leased`. Exit 2 already means "bad input /
rejoin / rate limited", so a separate code (e.g. 6) or `Leased` plus a `pending_request`
field in `--json` would be clearer than reusing 2.

**Not yet (tier 0):** a pending cap for on-behalf blob writes (text's `approvals_backlog`;
see amendment 11), participant erasure on blob docs, automatic version retention, the blob
store's fuzz target, and hashing outside the session lock (a large outside save is hashed under it
today). Purge is in [Erasure](#erasure).

### The structure index

A file type can have its structure read into a tree of **nodes** kept beside the blob:
`BlobPack::index_spec` turns it on (a pack without it behaves exactly as before: no event, no
table, nothing to run). The kit knows nodes, keys, keyed hashes and caps, and no format
([`index`](../crates/base/src/index/mod.rs)); a pack's words go in a node's `kind`, `attrs`
and `flags`.

**The kit starts no thread.** When a version commits, a pack that indexes it, a size within
`blob_index_max_bytes` and no row yet emit `AuditEvent::IndexWanted { key, version }`. The
host later calls `BlobSession::index_job(Some(version))` (`None`: the current one): an
`IndexJob`, or `None` when nothing is due (a job is out, the row exists, or it can't be read).
It runs the job off the session lock: in-process with `run()`, or in a sandboxed worker with
`open()` (`IndexInput` and the limits) and `commit_wire(input, bytes)` (bytes from
`index::index_to_wire`). `BlobSession::index_status(version)` says where a version stands
(`Ready`, `Pending { running }`, `NotIndexed { why }`, `NoIndexer`); `index_view(version)` reads
it back, host-internal like `status()` ([Reading the index](#reading-the-index) has the
typed reads with rights). A verb on an unindexed version returns `MPC-E713 index_pending` (exit
1, `details.retry_after_ms`), never blocks.

**What a job trusts: nothing.** The worker parsed a hostile file. A result on the wire is
bounded before it is decoded (`IndexLimits::wire_max`, a node count over `max_nodes` stops the
read). A draft from any source then passes `shape`: node count and depth against the caps,
every string and map against its `INDEX_*` limit, every parent an earlier node. Over a cap, the
refusal is **recorded** (`NotIndexed { TooManyNodes | TooDeep | IndexTooBig }`, so the same file
isn't tried again): tier 0 is untouched. Malformed: `MPC-E714 index_bad_result` (exit 1), nothing
recorded, and the job can be run again. A job reads its stream to the **verified end** before
recording, even when the pack or worker stopped early: a damaged blob is `MPC-E705`, nothing
recorded. The commit re-checks in its own transaction that the version still exists, still
holds this blob and isn't purged, and that the blob row is still there: a job racing a purge is
`MPC-E717 index_stale`, and can't put a row back.

**The tables.** `blob_struct`, `(space no, blob id, pack, format)` → one row (the same bytes in
two docs or versions share it; a format bump is recomputed, the older row goes with the next
commit). `blob_struct_keys`, `(doc, version)` → minted keys, per doc. Both are created by the
first commit: a store with no index has no table, and the additive rules apply (a store with
one that an older kit opens: purge and rewrite refuse, reads and edits work). A row exists only
while its blob row does: it goes in the transaction that removes the blob
(`blob_remove_unreferenced`, `blob_purge_space`), `BlobStore::gc` sweeps any left by an older
kit, and a rewrite doesn't copy them. A purged version whose blob is shared keeps the row; only
the overlay for that version goes.

**Keys and hashes.** A node's key is its native ID when the file gives one, unique in this
version. Otherwise (none, or the ID is duplicated: every holder, and that native address becomes
ambiguous, the native ID stays readable on the node) the kit mints `@k:r<version>.<n>` once.
Keys carry forward: from the same blob in this doc (a restore is the same content, same keys),
else the nearest indexed version of the doc, by kind + name + parent path, then position
(`KeyClass::Minted { weak: true }`, which an anchor reads as suspect); a tie never pairs. A
pack hands the kit raw digests (`Digest`), and the kit stores only `HMAC-SHA256(a key derived
from the space key, digest)`: not comparable across spaces, and no plain content hash.

**Agents.** `BlobPack::agent_writes` (default allowed); `AgentWrites::Refused` makes an agent's
`write` and `expect_save` refuse `MPC-E715` (exit 2), and the type's own verbs too;
`AgentWrites::VerbsOnly` refuses an agent's `write` and `expect_save` the same way and admits
its verbs ("Verbs on a blob doc"), whose output the kit checks with the pack's own index. Restores are allowed: they make no new
bytes. `ParticipantKind::App` viewers are not covered: an App is not an agent, and writes as its
host grants.

**Overlays and format bumps.** A key overlay records the pack and format it was minted under;
under any other it is absent, so a format bump re-mints (keys minted earlier don't carry into a
new format), and an overlay never lands on rows it wasn't made for. Within one format keys are
written once: the first job or read wins, and a late job (one that outlived a session unload)
changes nothing already shown.

**The view items (row format 2).** What a view of a version draws that a node's plain fields
don't say comes from the pack's reader with the rest, so the file is parsed where the reader
runs (the host's sandboxed worker), never in the session: per node a `NodeView` (its box on the
page as `ViewGeom`: composed through its groups, or inherited, with rotation, flips and
`approx`; the field kinds its text holds; the text a view shows, a table's rows or a slide
number at its position; `editable_text`; the fonts it uses, as indexes) and a render digest
(`DraftNode::render`, keyed like every digest: `IndexNode::render_hash`), and per doc the fonts
(`IndexDraft::fonts`). The draft's check bounds them (`INDEX_FONTS_MAX`, words for field kinds,
the text limit, font indexes the draft lists); on the wire a draft with any goes as version 2,
one with none as version 1. The blob tier's `ViewIndex` takes them over the plain fields
(`ViewIndex::blob`).

- **Stored as row format 2** (`INDEX_ROW_FORMAT`): the fonts after the doc's attributes, each
  node's view and render hash after its fields. A row with none is written as format 1, byte for
  byte what a kit before them stored, so a pack that hands none sees nothing change. A row of
  format 1 reads with every item absent (`None`, empty): the view shows the plain fields, fewer
  details, never other ones. Any other format byte is `Corrupt`.
- **A pack hands them only from a format it bumped to for them:** `IndexSpec::with_older_format
  (older)` says this format's rows are format `older`'s plus the items. A draft with items from
  a spec that names none is refused (`MPC-E714`), nothing recorded. A version whose only row is
  of format `older` reads from it, `Ready`, the items absent and its minted keys that format's,
  and `index_job` offers a job that indexes it again under the new format (its commit removes
  the older row, as any commit does): optional, and until it runs the version shows fewer
  details.
- **Older kits (N−1).** A kit before row format 2 never reads one: it asks only for the older
  format, finds a version indexed only under the new one pending, indexes it under its own
  format (row format 1), and its commit removes the newer format's row (a commit keeps one
  format per pack and blob); back here the version reads from that older row, items absent,
  until indexed again. Had a row of format 2 reached its decoder, it would refuse it as damaged
  (`Corrupt`): the format bump is what keeps it from getting there. Rows of format 1 this kit
  writes are its own bytes. `tools/n1/n1.sh layout-index` / `node-index` checks both ways.

**A container's own record (row format 3).** A pack whose node record holds its children's (a
slide's record is its whole XML, shapes included) also gives that node its own record's digest,
`DraftNode::own`: the record with each child node's span replaced by a stand-in naming the child
(its key, else its place). The pack's promise: adding, removing or reordering a child changes
it, and when it is equal in two versions every byte that differs in the record lies inside some
child's record. The kit keys it like every digest (`IndexNode::own_hash`); `None`, the default,
leaves a node as before.

- **What it changes: the overlap checks only.** In an index diff, a node's change is **its
  children's alone** (`NodeChange::by_children`) when it is its record alone (`props` is
  `["record"]`, no field, name, text, content or place of its own), its own hash is there and
  equal in both versions, and a node whose parent it is changed in the same diff. `--base` and
  a revert leave out a node when both sides' changes to it are so: the children are compared
  themselves, so two edits to two shapes of one slide don't conflict. Any change of the
  container's own (an attribute, its children's order, an added or removed child, a field the
  index doesn't show) changes its own hash, and conflicts as before. Nothing else reads it:
  blame, diffs and outputs are as before, and `by_children` is never printed.
- **Known limit:** a node whose name the pack takes from a child (a slide's name is its title's
  text) is `renamed` when that child's text changes, a change of its own: reverting a title
  edit still refuses against a later edit to another shape of that slide, and `--base` alike.
- **Stored as row format 3** (`INDEX_ROW_FORMAT`): format 2's, and each node's own hash after
  its render hash. A row is written as the lowest format that holds it: with no own hash as
  format 2 (or 1), byte for byte as before. A format-3 row with no own hash, or a format byte
  past 3, is `Corrupt`. On the wire a draft with one goes as version 3.
- **The kit picks where they are stored.** A pack declares them,
  `IndexSpec::with_own_records()`; a draft with an own digest from a spec that doesn't is
  refused (`MPC-E714`, its reason naming the declaration), nothing recorded. A declared spec's
  rows and their minted keys are stored under `format + OWN_FORMAT_OFFSET` (2^24), a format no
  older kit asks for, whether or not the pack bumped its own format; reads take that format,
  then the pack's `format` (a row made before own records, or by an older kit), then its older
  format. A version read from either of the last two has no own hash, so its containers count
  as their own (a refusal, never a wrong pass) until `index_job` indexes it again.
- **Older kits (N−1).** A kit before row format 3 never asks for the offset format: it finds
  such a version pending, indexes it under its own format (row format 2 or 1), and its commit
  removes the offset row (a commit keeps one format per pack and blob); back here the version
  reads from that row, own hashes absent, until indexed again. So an older kit never decodes a
  row of format 3, even for a pack that declared own records without bumping its format.
  **Minted keys re-mint after such a round trip** (a format's minted keys are its own, as after
  any format bump); a node with its file's own ID keeps its key. Rows of format 2 an older kit
  wrote read here unchanged. `tools/n1/n1.sh layout-own` / `node-own` checks both ways, with a
  pack that bumped and one that didn't.

**Purge.** The row goes with the blob, and a version's overlay with the version. A
`purge_space_key` rewrites the store file too (`PurgeReport::index_rows_removed`,
`store_rewritten`): a space's rows hold names and text, and the key's own bytes must leave the
file ([Host cache keys](#host-cache-keys)). GC
removes rows without rewriting the file, as a doc delete does: their old bytes stay in freed
pages until a later rewrite, and a purge is what leaves no bytes behind.

### Anchors

Where a comment is pinned ([`anchor`](../crates/base/src/anchor.rs), pure: no store, no file
type). An `Anchor` targets the whole doc or a node by its key (`@n:42`, `@k:r4.1`), and keeps what
identified the node when it was made: its `Fingerprint` (kind, name, bounds, keyed content hash,
weak IDs), the pack's
opaque `hint`, and `last_seen` (a record of where it was last found, never where it points).

**One state per version**, computed on read by `anchor::resolve(anchor, version, nodes, rules)`,
never stored as the anchor. The first row that applies:

| # | State | When |
|---|---|---|
| 1 | `suspect` (`duplicate_key`, `weak_key`) | several nodes hold the key; or the key was carried from the version before by position alone |
| 2 | `orphaned` | the key is gone and no node is a candidate |
| 3 | `suspect` (`candidate_only`) | the key is gone and some node is a candidate |
| 4 | `suspect` (`hints_purged`, `kind_changed`, `identity_doubt`) | found, but a purge took the fingerprint; or the pack doubts it |
| 5 | `hidden` | found, not visible in the tree |
| 6 | `hint-stale` | found, the pack says the hint is off |
| 7 | `attached` | otherwise; a doc anchor always |

The file type's half is two defaulted `BlobPack` methods: `judge_anchor(was, hint, now)` (the
default: another kind is `kind_changed`; renamed **and** moved past its old diagonal **and** with
other content (or content unknown) is `identity_doubt`; a plain rename, a plain move or a content
edit is the same node; never `hint-stale`, the kit can't read a hint) and `anchor_candidate(was,
hint, node)` (the default: the same kind with a weak ID in common, or the same name). The judge
sees only the anchor's fingerprint and the later node: the fingerprint carries the anchored
version's content hash, so no older index is read. A weak ID (a placed item's, which several
nodes may share) only ever makes a candidate, never an identity. Candidates (at most 8, in reading order) are suggestions:
**an anchor is never moved silently**; only a re-anchor moves it.

### Annotations

Comment threads, per doc, in five additive tables created by the doc's first comment
(`annot_threads`; `annot_comments`: the only copy of each body; `annot_log`: one row per op,
never a body; `annot_thread_log`: each thread's history rows; `annot_changed`: each thread's
last change). A store no comment reached has none, and a host that hasn't adopted comments
sees no change: no table, no event, no verb in `Registry::for_tier`. The table, its ops,
rights, events and purge don't look at the anchor's target, so text, grid, CAD and 3D anchors
come with their resolvers only. Blob docs have them now:

| Call (`BlobSession`) | Verb (`run_annotation`, `run_tool`) | Needs |
|---|---|---|
| `comment(conn, NewComment)` | `comment (--doc \| --node KEY [--version V] [--hint H]) --body T [--mention P]… [--proposal PATH]…` | comment (+ history for an older V) |
| `reply(conn, t, body, mentions, attachments)` | `reply ann-N --body T …` | comment |
| `resolve`, `reopen` | `resolve ann-N [--reopen]` | comment |
| `delete_comment(conn, t, n)` | `comment --delete ann-N [--n N]` | comment, and the author, the person it was for, or an owner (`MPC-E117`) |
| `thread(conn, t, version)`, `comments(conn, &ThreadQuery)` | `comments [--open \| --resolved] [--version V] [--on KEY] [--since SEQ] [--after ann-N] [--limit N]` | read (+ history for an older V) |
| `annotation_log(conn, t, since, limit)` | `comments --log [ann-N] [--since SEQ]` | read and history |
| `reanchor(conn, t, NewAnchor)` | `reanchor ann-N (--doc \| --node KEY [--version V])` | comment |
| `purge_annotations(conn, AnnotPurge)`, `erase_participant(conn, pid, pseudonym)` | (the host's purge) | owner |

`Registry::for_blob_pack` lists the verbs (any pack: a doc comment needs no index;
`Registry::with_annotations` adds them to any other registry), and `BlobSession::run_tool`
hands them to `run_annotation`: one line a thread and a comment, or JSON with `--json`.

- **Rights.** `Rights::comment` is implied by edit (a product ruling); a read-only share
  comments only when the host grants it (`Rights::read_only().with_comment(true)`). Refused:
  `MPC-E116 forbidden_comment`, exit 3. A reader without history sees no copy of a node from
  an older version: not the fingerprint or `last_seen` taken there, and no resolution against
  an older index (`resolution: None` until the current version's index is recorded).
- **Attribution.** Taken from the connection's participant. Ids (pid, on behalf of) over 256
  bytes are refused at the write (`MPC-E115`, the host's to fix); a name or surface over 256
  bytes is cut at a character boundary. A row is never refused for its length when read, so
  everything written reads back and purges.
- **Outside the versions.** A comment makes no version and no undo step; an agent's comment on
  someone's behalf records `on_behalf_of` and starts no approval. Comments aren't editable: a
  correction is a reply or a delete, so each body has one copy. Calls take the session lock
  only to admit the caller (and copy an App viewer's handles), and share the pid's edit rate
  bucket. A call reports the thread as its transaction left it, and its event is emitted from
  that: a committed change never reads back as a failure.
- **Anchors.** A node comment names a key in a version's index (pending: `MPC-E713`; a type with
  none: `MPC-E711`, where `--doc` still works; no such node, or a key several nodes hold:
  `MPC-E321`). Names and `#N` are the read side's to turn into keys. The transaction that
  writes an anchor's copy of a node (a comment, a re-anchor, an index record) re-checks that its
  version is still live: a purge that won the race is `MPC-E712` (purged), nothing written.
  Each thread's anchor is resolved at the version asked; when that version's index isn't
  recorded yet, against the newest earlier one that is (`AnchorResolution::current` false, at
  most 32 versions back). When an index job records a version, the node-anchored threads are
  resolved off any transaction (one key map for all of them), and the changed records
  (`last_seen`, the state) applied in one short transaction that skips a thread changed
  meanwhile; `AuditEvent::AnchorState { was, now }` is emitted for each applied change.
  Nothing moves an anchor: only `reanchor`, and only a `ParticipantKind::Person`'s applies;
  anyone else's is recorded as `Thread::pending_anchor`, which a person confirms by
  re-anchoring to it (the history keeps both rows).
- **Delete** clears the body (and its mentions and attachments) at once, with no undo; who
  and when stay. Its old bytes stay in the store file's freed pages until the next rewrite (any
  purge rewrites it); `purge_annotations(AnnotPurge::Comment(..))` is the way to leave none now.
- **Purge.** `AnnotPurge::Comment`, `Thread`, `Text` (whole or by any 8-byte window,
  at least 8 bytes) and `All` clear bodies, and (but `Comment`) the anchors' copies of node names
  and hints; a `Purged` history row per thread; the store file is rewritten. A version purge
  (`BlobSession::purge`) takes the hints and fingerprints of anchors made on that version and
  the `last_seen` of anchors last seen there, in the same transaction (a node's name is that
  version's content): they read `suspect` (`hints_purged`) while their key is found. A cleared
  anchor stays cleared: no index record puts a `last_seen` back until a re-anchor. A doc
  delete takes the five tables (`DOC_TABLES`). Annotation purges add
  `NotReached::SentNotifications`: the notifications the host sent are its own copies.
- **Erasure.** `erase_participant` replaces the pid by the pseudonym in every attribution of
  the doc (its versions and approvals, threads, comments, mentions and history), clears the
  bodies the erased participant wrote or an agent wrote on their behalf, removes their
  connections and rewrites the store. It refuses what `Session::purge`'s erasure refuses (an
  empty, equal or reserved pid or pseudonym; the owner erasing themselves), a pseudonym over
  256 bytes, and one that is already a participant's (present, or in the doc's records). It
  holds the session's annotation gate alone: comment writes hold it shared from admission to
  commit, so none admitted before the erasure commits after it.
- **A promoted doc** (tier 0 → text, which keeps the doc id) keeps its threads, and the text
  doc's purges reach them in the purge's own transaction: a purge by text (or of changes)
  clears the bodies and anchor copies its needles match, a participant erasure renames and
  clears as above, and a purge of the whole history clears every anchor's copies of tier-0
  node content.
- **Events.** `AuditEvent::Annotation { seq, thread, comment, op, pid, on_behalf_of, mentions,
  anchor_key }`, never a body: the host notifies the mentions, reading the body with
  `thread()`. A tab catches up with `comments(.. since: head)`: `head` is the doc's change
  seq, and every change counts, history row or not (an erasure's renames, a purge's clears, an
  anchor's new state). It reads one row a thread.
- **App viewers** get handles for every pid in threads, comments, mentions and the history, as
  for the rest of tier 0; a mention they pass is a handle.
- **Limits** (`Config`): `annot_body_max_bytes` (16 KiB), `annot_threads_max` (10,000 per doc),
  `annot_comments_max` (1,000 per thread), `annot_thread_log_max` (4,096 history rows a thread:
  past it the ops that only toggle or move a thread, resolve, reopen and re-anchor, are
  refused; replies, deletes and purges always fit): `MPC-E907`, exit 2. At most 32 mentions,
  refused before any is read. A thread's history is read through its own index, and every
  history read is bounded by its limit. Unknown thread or comment: `MPC-E320`, exit 4.
  (`MPC-E906` belongs to other work.)
- **Parity.** `parity::check_annotations(pack, bytes, node)` runs every annotation action both
  ways (the typed call as a person, the verb as an agent) and compares the threads, comments,
  history, exit and output; the one documented difference is the re-anchor proposal.
  `check_blob` runs it for a registry that has the verbs (`for_blob_pack`), so a pack's blob
  list names them under the annotate and mention rows.

### Reading the index

The typed reads a host's views call, each with a connection, rights asked on every call
(read; read and history for a version that isn't the current one, a diff and a blame, as
`show --version` and `blame` are) and an App viewer's handles:

- `index_list(conn, &ListQuery)` → `Outline`: every node the query keeps (a version, a kind,
  down to a depth; 0 the roots) in **outline order**, a depth-first walk with each node's
  children in sibling order. Each carries its `position`, the `#N` of that walk; a filter never
  renumbers. No text, attributes or hashes.
- `index_nodes(conn, addrs, version, depth)` → `NodesRead`: one entry per address, in order, the
  node in full with its ancestors and its descendants `depth` levels down; `None` for an address
  that names nothing, listed in `missing` with candidates (a name differing in case, or
  containing it; never chosen). At most `INDEX_ADDRS_MAX` (256) addresses.
- `index_diff(conn, from, to)` → `IndexDiff`: per node `added`, `removed`, `moved` (another
  parent, or out of the longest run of shared siblings that kept their order: a node that only
  shifted because a sibling came or went is not moved), `renamed`, `props` (kind, visible,
  bounds, `attrs.<k>`, `flags.<f>`, or `record` when only the record changed), `content`,
  `text`. In `to`'s outline order, then the removed ones.
- `index_blame(conn, version)` → `IndexBlame`: per node, the version that made it as it is
  (walking back while the node is unchanged: record, content, text, name, parent, fields) and
  who set that version. Only indexes that exist are used: a version with no index stops the walk
  (`stopped_at`, `missing`), as do `BLAME_WALK_MAX` (256) versions, and the rows it didn't settle
  say `settled: false`. Same bytes as the version after it are walked through without a read.
- `node_labels(conn, keys)`: name, kind and shown, per key, in the current version, for a roster
  whose regions are node keys (`set_region` stays a plain string; the host joins the two).
- `status()` gains `index: Option<IndexStatus>`: the current version's (`None` for a type with no
  index).

None of these pages: the verbs do. `index_view(version)` stays host-internal, with no
connection.

**Addresses: the kit's one grammar** (`crate::addr`, forms native, key, `#N`, name). `@k:…` a
minted key, a native ID the file's own, `#N` the Nth node of the version read (which the output
reports), `name:X` or a bare word the one node with that name. A number is never a position (`2`
is a name). A name or native ID two nodes share refuses the read: `MPC-E170`, exit 2, every
holder in `details.candidates` by key and place. Nothing resolves to "the nearest" or "the
first".

**The verbs: `BlobSession::run_tool(conn, argv, &ToolOptions)`.** The pack names them
(`IndexVerbs`: `part list`, `part show`, `part diff`, `part blame`), the kit adds `outline` and
`node` as other names for the first two, and claims by node (below). Each verb is a
parser over the typed call, so a verb and a view see the same thing; `--json` (or
`ToolOptions::json`) prints the page as compact JSON, and the typed results' `to_json` print the
same page whole. The show verb exits **4** with `MPC-E172 address_not_found` when any address
names nothing: every address is still listed (`null` for the missing ones), and the refusal's
`details.missing` says what exists. `<show> ADDR --text` prints one node's text whole, as it is.
Every other verb of a blob doc is its own call (`cat` is `read`); a type with no index refuses
`outline`, `node` and `claim` with `MPC-E711`. Output is fenced: names and text come from the file.

**Pages and cursors.** A read returns at most `ToolOptions::read_budget` bytes
(default `READ_BUDGET`, 32,768; at least `READ_BUDGET_MIN`, 16,384) per page, in text and in
JSON: an item counts as the larger of its two forms, so a page cut once is the same page in both
and its cursor means the same thing; the fence isn't counted. An item that couldn't fit a page
by itself is shortened a step at a time, each step saying what it left out and the read that
returns it: a node's text (`text_omitted`, `text_bytes`, `text_read`: `<show> ADDR --text`);
its descendants, to those that fit (`descendants_total`, `descendants_read`: `<list> --under
ADDR --depth D`, which pages); every field, strings to 256 bytes (`<field>_bytes`), lists and
attributes to 16 entries (`<field>_total`, `attrs_cut`), with `read` (`<show> ADDR --whole`: the
node and its ancestors in full; a diff's change, both versions; a blame row, `log`); and last a
stub: key, place, `omitted`, its size and `read`. A node read's misses come on its first page
only, at most a quarter of the budget, with `missing_total`; at most `CANDIDATES_MAX` (20)
candidates per miss or ambiguous address, with `candidates_total`. Past it, the page ends
`truncated: true` with a cursor: `c1.` and hex of the version read, the next item's offset and a
tag, `HMAC` under a key derived from the space key over the doc key, the version, the verb, the
arguments that pick the items (not the output mode) and the offset. No path, no workspace. Pass it
back with `--cursor` and the same arguments. Another version (a read of the current version after
an edit; a read of a named version keeps its cursor), doc or arguments: `MPC-E173 stale_cursor`,
exit 1. Not a cursor: `MPC-E174 bad_cursor`, exit 2. `--no-truncate` past the budget: `MPC-E175
over_budget`, exit 2, nothing read, whenever the whole answer is over the budget (more pages,
or an item shortened). Rights are asked before a cursor is looked at.

**The registry: `Registry::for_blob_pack(&pack)`.** `for_tier(Tier::Blob)` and, for a pack with an
index, its verbs as kit verbs of tier 0 (`VerbSpec::is_index`), all but the export verb through
`run_tool`. A pack with no index gets exactly `for_tier(Tier::Blob)`, and `for_tier` never lists
these. Refused: a name that isn't two lowercase words, whose first word is a kit verb's (`outline`,
`node` and `claim` included), or two of one name. The parity rows are the whole-doc read (list,
show), history (diff), blame, export and the caret row (the claims, though the caret row isn't a
tier-0 row: a pack that indexes lists it). `parity::kit_index_cases(verbs, first, second)` checks
them on two versions of a file the pack gives; the export verb's case is the pack's.

**Export by node** is the host's export with `export::NODE_OPTION` (`node`, the key): the host
resolves the address with `index_nodes` at the version it exports, so an exporter never sees a
name or a position, and an exporter that can't write a node's kind refuses with
`ExportError::NeedsRenderer` (`MPC-E716`, exit 4). The kit runs no exporter.

### Across an outside save

A node key is the kit's to keep only while the kit writes the file. When another program saves it
(an outside save taken in by `file_changed` or the stat backup, or one kept as a conflict: a
version whose reason is `External`), the file type's own index reads the new bytes and the keys
pair by what that program wrote: a writer that renumbers its objects can give an old key to
another thing. Kit writes, verbs, restores and merges are not outside saves.

**The pack says what it knows of the writer: `BlobPack::save_pairing(&SaveFacts) ->
SavePairing`**, asked of each outside save a read crosses, with the save's version, whether it was
kept as a conflict, and the indexes of the version before it and of the save (read from the stored
rows; the root attributes are in each index's `attrs`). Default `Unknown`.

- `Proven`: the writer keeps every key's meaning. Answers across the save are plain.
- `Unknown`: each key present on both sides of the save is judged, **the node in the version just
  before the save against the node in the save** (`BlobPack::judge_across_save`), never against
  an anchor's original fingerprint: an honest rename by one write and an honest content edit by
  another stay the same node. The default judge is the pack's `judge_anchor`, then the kit's
  tighter rule across a save (`anchor::judge_across_save_by_default`): another kind is
  `kind_changed`; renamed **and** either its content changed or it moved past its old diagonal
  (counted only when both bounds are known) is `identity_doubt`. A pack whose own judge should
  stand alone across a save overrides `judge_across_save`.
- `Reissues`: the writer is known to reissue keys. A diff across it is refused and an anchor
  across it is never `attached`.

**`index_diff`** carries, per outside save in `(from, to]` (oldest first), `saves`: its version,
`pairing` (`proven`, `unknown`, `reissues`, or `unchecked` when an index needed to ask is
missing) and `keys_kept: {kept, of}` (the keys present on both sides, of those present before it;
null when an index is missing). A row in doubt carries `identity: "doubt"` with `identity_save`
(the save's version) and `identity_judged` (`kind_changed` or `identity_doubt`); a row whose
crossing couldn't be judged, `identity: "unchecked"` with `not_indexed` (the version with no
index). Rows that cross no save, or no save in doubt, are as before; so is a diff that spans no
outside save (no `saves`). An added or removed row isn't judged. A save whose pack says
`Reissues` refuses the whole diff: `MPC-E722 keys_reissued`, exit 1, `details.save` the newest
such save, and the widest diff that doesn't cross one, `details.safe_from` to `details.to`.

**Anchors** found at a version and the same by their fingerprint are judged across each outside
save after the version they were made at, the same way: a doubt reads `suspect` with the existing
`identity_doubt` or `kind_changed` (no new stored state); a `Reissues` save leaves them
`suspect`, never `attached`. The state an index job records for each anchor (and its
`AnchorState` event) is judged the same way, from the recorded indexes, with a version's keys
taken as a read takes them (minted, carried and stored when none were recorded yet), so a read
and the recorded state never disagree.

**`index_blame`** walks on through outside saves; a settled row whose version is an outside save
says so: `ends_on: "outside_save"` (`NodeBlame::outside_save`). The node was changed in that
save, or its key renumbered by it.

### Claims on nodes

`claim_nodes(conn, keys, ttl_ms, note)`, `renew_claim`, `release_claim`, `claims`: the CSV
claim model on a whole-file doc. A claim names node keys of the current version's index (every
key must be a node now; no index yet: `MPC-E713`), lasts `claim_default_ms` unless asked (at most
`claim_max_ms`; 0 refused), and carries its note. **Advisory** but for agents under
`ClaimPolicy::Respect` (below): it never refuses a person's write, a restore or a lease (the
lease guards the file). Another
participant's live claim on one of the same nodes refuses a new one: `SessionError::NodesClaimed`,
`MPC-E301` `claimed`, exit 5. Limits as any claim's (`claims_max`, `claims_per_participant`, 256
nodes, a 1 KiB note). Memory only. Under `ClaimPolicy::Respect` a node claim refuses an
**agent's** change to a node someone else claims: its file-type verbs
([Verbs on a blob doc](#verbs-on-a-blob-doc)), and its whole-file writes (below).

**A hold's reach.** A pack says, per node kind, how far a hold on a node of that kind reaches
(`BlobPack::hold_reach`): `HoldReach::Node` (the node; the default), `Subtree` (the node and
everything under it: a block's definition) or `Members(attr)` (the node and every node whose
attribute `attr` is the node's key: each entity on a layer). Under `ClaimPolicy::Respect` an
agent's verb is refused (`MPC-E301`, naming the holder) when a node it changes is inside the
reach of a node someone else holds, the reach read at the version the verb runs on and in its
output: a member put on a held layer after the hold is covered. A person's change is never
refused.

**A hold binds an agent's whole-file write.** With `BlobWriteOptions::policy(ClaimPolicy::Respect)`
on `write_with`, `write_bytes_with` or `expect_save_with`, an agent's write is checked while
someone else holds a node: its bytes are read with the file type's own index off the session
lock (a streamed write is first spooled to the blob store's temp folder, then stored from the
spool), diffed with head's index, and refused when a node it changes, adds or removes is inside
a hold's reach (`MPC-E301`, naming the holder; nothing is stored). Head not indexed yet is
`MPC-E713` (retry). A write the index can't read within its limits, or at all, can't be checked,
and is refused while the holds last (`MPC-E306` `hold_unindexable`, exit 5, `details.holders`):
change the doc through the file type's verbs, or ask the holders to release. A hold taken while
a write uploads (none when it was admitted) can't be judged against it, so the write is refused
naming that holder; the same call again is checked. With nobody else holding a node, under
`ClaimPolicy::Ignore` (the default), for a person, and for a file type with no index, a write is
as before, with no index read. A checked write's read seeds the new version's index, as a
verb's does. An agent's `restore` isn't checked.

It ends on release, expiry, its connection leaving (`ClaimEnd::Left`), and `ClaimEnd::Deleted`
once a version's index holds none of its nodes (checked when that index exists; a claim isn't
ended by an edit: a whole-file save can't say a claimant was done). **No index is decoded under
the session lock:** a claim reads the current index off the lock, then takes the lock again and
re-checks the connection, the others' claims and the limits; the check against a new version
runs off the lock before the roster, `claims` and `tick`, once per version. `ClaimInfo::span` is
`ClaimSpan::Nodes { keys }`; `lines` is display only (root `index`, the first and last node's
`#N`). The roster's `claims` list them, and `AuditEvent::ClaimTaken` / `ClaimEnded` report them as
for text. The verbs: `claim --node ADDR... [--version V] [--ttl MS] [--note TEXT]` (an agent's
`#N` names its version, `MPC-E171` under `PositionalMode::Refuse`; a missing address claims
nothing, `MPC-E172`), `claim --renew [--id ID] [--ttl MS]`, `claim --release [--id ID]` (exit 1:
none), all through `run_tool`.

### Verbs on a blob doc

A file type's pack may give its blob docs **verbs of its own** (`BlobPack::verbs`): `part set`,
`slide add`. A verb is a pure function from a version's bytes and its arguments to a **plan**
(`BlobPlan`): the byte ranges to replace (`Span { at, len, with }`; `len` 0 is an insert),
in order of `at`, none overlapping (an insert at the offset where a replaced range starts goes
first). The pack never writes the output: **the kit applies the plan**, copying every other byte
from its own verified reader of the version, so every byte outside the ranges is the input's by
construction. `BlobSession::run_tool` runs them, before the structure index's verbs;
`Registry::for_blob_pack` lists them (`Source::Pack`, tier `blob`, through `run_tool`), and
`capabilities` gives each one's `merge`, `input` and `word`.

**A verb** (`BlobVerb::edit` or `BlobVerb::read`) has a name of one or two lowercase words, a
usage line, its exits, the person actions it serves, and:

- `input`: `VerbInput::Stream` (a verified stream it must not hold whole: any size) or
  `VerbInput::Whole` (read into memory; a version over `blob_verb_max_bytes` refuses `MPC-E728`
  before the verb runs);
- an edit verb's `merge`: `VerbMerge::Pack` (the pack's merge covers what it changes:
  `can_merge()` must be true) or `VerbMerge::Lease` (it runs only while the caller holds the
  lease themselves, `MPC-E718` without it, and every result carries the note `lease_only`: a save
  by a person's app meanwhile keeps both copies instead of merging the agent's work away);
- an edit verb's `word` (`BlobVerb::with_word`): its past tense for results (`moved`,
  `renamed`), lowercase, never empty. `capabilities` lists it, and the verb's result carries it
  as kit data (`changed.word`), on a dry run and a real run alike.

The function gets a `BlobVerbCtx` (the version, its size, its structure index as stored, with
`node(addr)`, `json()`, the merge bound and the plan caps) and the arguments after the verb's
words, with the kit's own flags taken out (`--if-version`, `--base`, `--dry-run`, `--expect`,
`--json`, before any `--`). It returns `BlobVerbOut`: the plan (none for a read), stdout, `data`,
the node keys it changes (`touched`) and adds (`created`), optionally the address it is
about (`viewing`), and a read's next page (`next_page`: the arguments of the same verb's call
that reads it, which the host gets as `ToolOutput::next_call` in text and as the result's
`page.next`); or `BlobVerbRefused`: a usage error (exit 2), or one of the pack's own
refusals by id (`BlobPack::errors`, `<PACK>-Ennn` under the index's pack name), reported as a
live pack's are.

Two more asks of `BlobVerbCtx`, looked up only when the verb asks, at most once per run (a verb
that asks neither costs nothing; a plan on a moved head runs again and asks again):

- `mint_floor()`: the doc's mint floor ([The mint floor](#the-mint-floor)).
- `last_changed_by_caller(key)`: whether the caller made node `key`'s last change, from the blame
  by node of the version the verb reads (as `index_blame` walks it, "Reading the index").
  `Some(true)` only when the node's row is settled and its version's author is the caller;
  `Some(false)` when another participant made it, and when the row is unsettled (the walk stopped
  at an older version with no index, or after `BLAME_WALK_MAX` versions): **an unsettled row is
  never the caller's**. `None` when the version has no index or `key` names no node in it. On a
  batch's stage, a node an earlier call of the batch changed or added is the caller's. The walk
  goes back only as far as the keys asked need, each older index read once per run for all of
  them: a node changed at head costs one step, and a run that asks every node costs at most one
  `index_blame`. It needs no history right: it tells the caller only about their own changes.

**The registry refuses** a pack whose verbs break the rules (and such a pack's verbs run
nothing, exit 2): a name that isn't one or two lowercase words; a first word that is a kit
verb's (any tier, `outline`, `node`, `claim`, the annotation verbs' and `batch` included) or a
name the index already has; a name twice; an edit verb on a pack with no structure index (the
kit checks every output with it), or with no merge; `VerbMerge::Pack` on a pack that can't
merge; a verb serving no person action; an exit outside the kit's table; an edit verb with no
word, or one not lowercase; refusals with another pack's prefix.

**One edit, step by step:**

1. **Admit, under the session lock:** edit rights, the edit rate bucket, a declined file, agent
   writes (`MPC-E715`), someone else's lease (`MPC-E701`, exit 5), a `merge: Lease` verb without
   the caller's own lease (`MPC-E718`), then `--if-version V` (head must be `V`, else
   `MPC-E110`). `--base V` newer than head is `MPC-E110`; head itself is the plain case; an
   older `V` is checked per node (below, "`--base` per node"). The verb takes **no lease** to
   plan: another agent's verb on the same doc plans at the same time, and neither is refused
   for the other merely running (a lease someone took themselves, or a whole-file `write` in
   progress, still refuses with `MPC-E701`).
2. **Plan, off the lock:** the verb runs on head, whose structure index must exist (a version
   a verb made has it at once, below; another, an outside save say, waits for the host's index
   job: until then `MPC-E713`, retry); the plan is checked (in order, apart, inside
   the version, at most `blob_verb_max_spans` ranges and `blob_verb_max_insert_bytes` new bytes;
   otherwise `MPC-E725`, a pack bug; a read verb returning ranges is one too), then applied over a
   verified reader of head, streaming into the blob store, uncommitted. An empty plan changes
   nothing: exit 0, `changed` null, no version.
3. **Check, off the lock:** the plan is applied again, read by the pack's own index, and the
   output's index is built in memory as an index job would record it; the pack refusing it is
   `MPC-E727`. The output's index diff against head's must name only nodes the verb declared
   (`touched`, `created`), else `MPC-E726` (`details.keys`). `--expect DIGEST`: the output's
   digest must be `DIGEST`, else `MPC-E729`.
4. **Commit, under the lock:** the caller is admitted again and the leases checked again. When
   head moved meanwhile (an outside save), the verb plans once more on the new head (nothing was
   committed, so nothing applies twice); a plain call plans once more, then `MPC-E110`; a
   `--base` call plans again on each move, checked per node against its base every time, up to
   `BASE_REPLANS_MAX` (64) times, then `MPC-E110`; a move under `--if-version` is `MPC-E110`.
   Under `ClaimPolicy::Respect` an agent's change to a node someone else claims is `MPC-E301`
   (exit 5). Then, holding the automatic lease only for the commit (taken and released under
   the same lock, as `LeaseAcquired` and `LeaseEnded` events, when nobody holds one), one
   version (`BlobReason::Write`, author, via, on-behalf-of, the host's turn), its verb in
   `blob_verbs` in the same transaction, the write-back and the index job asked for, as a
   write's. The same bytes as head record nothing. A dry run takes no lease at all.

5. **Its index, off the lock:** the version's structure index is recorded from the pack's
   draft the check already read (the same bytes), exactly as the host's index job records one:
   the same checks and limits, the keyed row, minted keys carried from the version before, and
   `AuditEvent::IndexReady`. So an agent's next verb doesn't wait for a job; the job the commit
   asked for (`IndexWanted`) finds nothing to do. A dry run records none.

**`--base` per node.** `--base V` with `V` older than head means "I read version `V`: apply my
call to head if nothing it changes was changed since `V` in a way that overlaps." In order:

1. `V`'s index and head's must exist: pending, `MPC-E713` (retry); none, `MPC-E712`.
2. **The verb runs at `V` too**, on `V`'s bytes and index, and its output is read with the pack's
   index as at head: its change there (`D_V`) beside its change at head (`D_H`). A node that left
   the call's selection since `V` is in `D_V` only, and still checked.
3. **Another program's saves** in `(V, head]` must be ones the pack proves keep node keys
   (`BlobPack::save_pairing`, `Proven`); otherwise `MPC-E719 base_across_unproven_save`, exit 1,
   naming the save (`details.save`) and the call's nodes (`details.addresses`; `next_step`
   reads them at head). The kit's own writes, verbs and merges between are fine.
4. **What changed since `V`** is the index diff from `V` to head. A node in `D_V` or `D_H` that
   is in it, where the two changes overlap, refuses `MPC-E723 base_moved`, exit 1. Two changes
   overlap when either is `added`, `removed`, `moved`, `renamed` or `content`; when both change
   the text (text is a field of its own); or when both are `props` sharing an entry
   (`attrs.<name>`, `bounds`, ...). A node whose changes on both sides are its children's alone
   ("A container's own record", above) doesn't overlap: its children are compared themselves.
   `details.conflicts` lists each as `{address, root:
   "index", key, field, by, change}`: the field, and who changed it in which version (the
   newest version since `V` whose index shows the node changed). Keys the verb creates (absent
   from `V` in `D_V`, from head in `D_H`) are never in conflict, so two concurrent adds land.
5. **Keys the kit minted** (the file gives the node no ID of its own) in `D_V` or `D_H`, created
   ones aside, refuse `MPC-E724 base_weak_key`, exit 2: guard such a call with `--if-version`
   head instead.
6. Otherwise the plan made at head is committed: the result's `version.base` is head and
   `version.base_given` is `V`.

A dry run makes the same checks in the same order and refuses alike.

Any refusal writes nothing: the uncommitted put is released and the write's own lease ends.
Messages never quote file content.

**Telling clients:** the kit has no event for a tier-0 doc's new version. A host tells its
clients from the call's answer: `ToolOutput::version_made()` is the version a verb made (`None`
for a read, a refusal, a dry run, or no change), as `BlobWriteResult::{changed, version}` is for
a write. A verb's version comes with the same audit events as a write's.

**The result** (`mpc.result/1`, a verb's `--json` or the host's option): `version` `{base, after,
if_version, base_given}`; `data` the verb's (else its stdout as text); and `changed` from the
index diff of head and the output, not from what the pack declared:

- `counts`: per node kind, `{kind, added, removed, changed}`;
- `units`: by node, `address` and `key` the node's key, `root` `index`: an added node is an
  `insert`, a removed one a `delete`, a moved one a `move`, a renamed one or one with other
  content or text a `set` (`field` null), and each changed property a `set` of that field
  (`attrs.layer`, `bounds`...; `before` and `after` its values for an attribute);
- `lines` null; `bytes` `{size_before, size_after, spans, removed, inserted, after_digest}`,
  `after_digest` being `sha256:<hex>` of the bytes the call stores (or would store).

`view` (the shape every edit result has) says where the change is: its `units` are the changed
index nodes in the diff's order (`live` false for a removed one), its `containers` their
containers in the output version (the nodes of the pack's `BlobView::container_kind` above
them; the last touched last), and its `address` the verb's own (`BlobVerbOut::viewing`, when
the address grammar reads it), else the container of the **last** changed node, else that
node. `cells`, `lines` and `time` are null on this tier; a read and a call that changed nothing
have none. A dry run's `view` is the real run's, and nothing is set from it (a tier-0 doc's
presence has no view address: its region stays the participant's own).

`notes` carry, as data, `lease_only` (above) and `merge_over_bound` `{size, max_bytes}` on
every verb result (a read's too) on a doc whose pack can merge and whose current version is over
`blob_merge_max_bytes`: "over the merge bound: if a person's app saves this file while you edit
it, both are kept as copies". `status()`'s `merge` gives the same bound as `{max_bytes, size,
fits}` (null for a pack that can't merge), and `BlobVerbCtx::merge()` hands it to a pack's own
info verb. In text, the notes are `note: ` lines on stderr.

**A dry run** (`--dry-run`) is the call up to its commit, by the contract in
[Dry run](#dry-run-one-contract-for-every-tier): every check above in the same order (the
commit's own recheck aside), charged as a read, no lease taken, the put released, nothing
recorded, written or asked for; `dry_run: true`, `version.after` null, and everything else the
real run's, `changed.bytes.after_digest` included. The real run with `--expect <that digest>`
stores exactly those bytes or refuses `MPC-E729`. A read verb refuses `--dry-run`, `--expect`,
`--if-version` and `--base` (exit 2).

**Records:** `blob_verbs` `(doc, version)` holds the verb's name and, for a batch, its calls (for a revert, also the version it took away: [Revert, undo and redo](#revert-undo-and-redo-on-a-blob-doc))
(names only: **no arguments are stored**, they can hold content; a file type that keeps a verb log
keeps them in it, which goes with the content: [The verb log of a version](#the-verb-log-of-a-version)).
It is written in the version's
own transaction, created lazily, removed with a version retention deletes and by a participant's
erasure (their versions and those made on their behalf), and kept by a content purge; a
promotion's tier-0 history carries it. An older kit reads and writes such a store as before and
refuses its rewrite (`MPC-E502`).

### The mint floor

A pack whose verbs mint IDs (a drawing's handles) must never mint one a version of the doc once
held: a reference to the old entity (an agent's, an undo in a person's app) would reach the new
one. The file alone can't say: another program's save may drop the entity with the highest ID,
and a counter field in the file may be missing or wrong. So the pack reports, per version, a
**mint floor** (`IndexDraft::with_mint_floor`, read from the version's own bytes: the highest ID
the version holds or points at, say, or its counter field if higher), and the kit keeps the
doc's: the most of every floor it has indexed for the doc.

- **Raised** when the kit records a version's index: a verb's output at its commit, an import or
  an outside save by the host's index job (in process or from a worker over the wire), in the
  same transaction as the index row.
- **Never lowered:** a version whose own floor is lower (a save that dropped the top entity), a
  restore, a revert and a purge change nothing. A purge keeps it (one number per doc, never
  content); a doc delete erases it.
- **Read** by a verb with `BlobVerbCtx::mint_floor()`: a pack mints above it, and above the IDs
  of the version it edits.
- A pack that reports none (`None`, the default) sees `None`; nothing is stored for its docs and
  nothing else changes for it.

**Records:** `blob_mint_floor` `doc` → the floor (8 bytes, little-endian), created lazily, added
with no format bump (`STORE_FORMAT` stays 6). An older kit ignores it and reads and writes such a
store as before; it refuses the store's rewrite (`MPC-E502`) once the table holds a row, as for
`blob_struct_keys`, and leaves a deleted doc's row for an open here to remove. Versions an
older kit indexed don't raise the floor. The index wire is version 4 when a draft has a floor
(version 3 and the floor); otherwise it is the lowest version that holds the draft, so a worker
for a pack with no floor sends what it sent before. An older kit refuses a version-4 frame.

**Limits:** the floor is raised only when the kit indexes a version. Bytes that already have an
index row (the same bytes indexed for another doc in the space) aren't indexed again, so their
floor doesn't reach this doc. A store that can't be read gives `None`.

### A batch of verbs

`BlobSession::run_batch(conn, args, calls, opts)`: an agent's calls of a file type's edit verbs
as **one change**. `args` are the batch's own flags (`--if-version V` or `--base V`,
`--dry-run`, `--expect DIGEST`, `--json`); each `BatchCall` is a verb of `BlobPack::verbs` with
its arguments, as `run_tool` takes them. A host's CLI can read one call per line:

```
k2 doc batch plan.dxf [--if-version V | --base V] [--dry-run] [--json] <<'END'
{"argv":["layer","rename","A-WALL","--to","A-WALL-EXIST"]}
{"argv":["entity","move","--on-layer","A-WALL-EXIST","--by","10,0","--unit","mm"]}
END
```

- **Each call plans on what the calls before it staged.** The stage is head plus one composed
  list of ranges over head's bytes, read through the kit's applier as a single verb's output
  is, with its own index: call k gets stage k-1's bytes (whole or as a stream, as the verb
  says; `blob_verb_max_bytes` bounds a whole read) and index (`BlobVerbCtx::index`, `size`).
  Its plan is checked against that stage, composed into the list, and the new stage is read
  with the pack's index and diffed with the one before: a node the call didn't declare refuses
  the batch at that call (`MPC-E726`).
- **`$N` and `$N.k`** in a call's arguments stand for the first (the k-th) node call N
  created (`BlobVerbOut::created`), 1-based, resolved just before the call runs; `$$` is a
  literal `$`. Naming a call that isn't earlier, or a node it didn't create, is a usage error.
- **Guards are the batch's.** A call carrying its own `--if-version`, `--base`, `--dry-run` or
  `--expect`, a read verb and a name that is no verb of the file type are usage errors (exit 2)
  naming the call. `--if-version V`: head must be `V` (`MPC-E110`). `--base V`: the whole batch
  is folded at `V` too, and checked per node as a single verb is ("`--base` per node", above),
  over every call's change; nodes the calls create never conflict. A conflict names the first
  call holding one of its nodes.
- **Admission and the commit** are a single verb's, once for the batch: rights, the edit rate
  (one token), agent writes (`MPC-E715` for the whole batch), someone else's lease
  (`MPC-E701`), and each `merge: Lease` call's own lease (`MPC-E718`, naming the call), checked
  when admitted and again at the commit. The batch plans with **no lease**, off the session
  lock; the automatic lease is held only around its one commit, so two agents' batches on the
  same doc plan at the same time. Under `ClaimPolicy::Respect`, each call's change is checked
  against others' holds with its reach (the nodes it changed, read at head, at the stage before
  it and at its own), in order: the first call reaching a held node refuses the batch
  (`MPC-E301`). A person's batch is never refused for a hold.
- **One version, one record.** The output is the last stage: its composed ranges are checked
  against head and the caps (`MPC-E725`), applied over head once, and committed as one version
  with one `blob_verbs` row: the verb `batch` and its calls' names, in order. Its structure index
  is recorded from the last stage's draft, so the next verb waits for no index job. When head
  moves meanwhile, the batch is folded again on the new head, as a single verb plans again.
- **All or nothing.** Any refusal (a call's usage, a pack's refusal, a stray node, a guard, a
  claim, a cap) applies nothing.
- **Limits:** `blob_batch_max_calls` (default 32, listed in `capabilities`) calls per batch; more
  are refused before any call runs (`MPC-E728`, `details.size` the count and `details.limit`
  the setting). A setting outside 1 to `session::BATCH_CALLS_CEILING` (1,000) refuses every
  batch as a usage error naming the setting.
- **A dry run** stops before the commit, as a single verb's: no version, no lease, charged as a
  read; its result is the real run's but for `dry_run` and `version.after`.

**The result** is a single edit verb's (`verb` `batch`, `changed` from head's index to the last
stage's, `changed.word` `batch`, the calls' stdout one after another as `data.text`, each
call's notes once), plus one field after `dry_run`, on a batch's result only:

- `batch`: `{calls, failed_at}`. `calls` lists each call as `{verb, word, created}` (its verb,
  its word and the keys it created), empty on a refusal; `failed_at` is the 1-based call a
  refusal names, or null (no refusal, or one of the batch as a whole: its flags, the call cap,
  admission, `--if-version`, head moving too often).

In text, a pack's refusal's summary starts `batch call <k>:` and a usage error names its call.

**What the person sees:** one version by the agent, its verb `batch` and its calls
(`BlobLogEntry::verb`, `calls`). The agent's `undo` (`BlobSession::run_revert` with
`RevertWhat::Undo`) takes the whole batch away as one change, as `restore` of the version before
it does ("Revert, undo and redo on a blob doc", below).

### Revert, undo and redo on a blob doc

`BlobSession::run_revert(conn, what, args, opts)`: take one version's change away from head, as
a new version. `what` is `RevertWhat::Version(K)` (`revert <version>`), `RevertWhat::Undo` or
`RevertWhat::Redo` (the caller's own). `args` are `--if-version V`, `--dry-run`, `--expect
DIGEST` and `--json`; `--base` is a usage error, because the revert checks each node itself.
Version 1 has nothing before it, so reverting it is a usage error too.

- **Who:** `revert` needs the version's author, the person it was made for, or an owner
  (`MPC-E105`), as a live doc's revert does. `undo` and `redo` only ever take the caller's own
  versions. Admission is a verb's: edit rights, the edit rate, agent writes, someone else's
  lease, `--if-version`.
- **The file type's merge does it:** `BlobPack::merge3_known` with `base` the bytes of K,
  `ours` head's and `theirs` those of K-1, and `base_is` `SaveBase::Revert`. A file type with
  no merge, or whose merge answers `Unsupported`, gets `MPC-E730 revert_unsupported` (exit 2),
  whose next step is `restore --version <K-1>`: that also replaces every change made since.
  Each of the three versions is bounded by `blob_merge_max_bytes` (`MPC-E728`).
  When K is head, nothing changed since K and the result is K-1's bytes, so the merge isn't
  asked: a merge that guards stale saves (it answers `Conflict` when `base` is `ours` and
  `theirs` differs) would refuse a revert, undo or redo of the head version.
- **Checked first, by node:** what K changed (the index diff from K-1 to K) against what
  changed since (from K to head), with `--base`'s overlap rule ("`--base` per node", above):
  a container whose change on both sides is its children's alone is left to its children, so
  reverting one shape's edit keeps a later edit to another shape of the same slide, while a
  change of the container's own since (its shapes' order, say) still refuses.
  An overlap gets `MPC-E731 revert_conflict` (exit 1), with `details.conflicts` naming each
  node's field, who changed it and in which version. A merge that finds a conflict the index
  doesn't show is `MPC-E731` too, with no conflicts listed. Another program's save in
  (K-1, head] must be one the pack proves keeps node keys, else `MPC-E719`
  (`details.base` K-1).
- **Then the verb path's checks:** the merged bytes are read with the file type's index
  (`MPC-E727` if it refuses them), and their change from head must lie inside what K changed
  (`MPC-E726`). Under `ClaimPolicy::Respect`, an agent's revert reaching a node someone else
  holds is refused (`MPC-E301`); a person's never is. When head moves meanwhile, the revert
  plans once more, then answers `MPC-E110`. A dry run stops before the commit, as a verb's
  does.
- **One version:** the caller's (`BlobReason::Write`), made with the automatic lease around
  the commit only, its index recorded from the check. Its `blob_verbs` row holds the verb
  (`revert`, `undo` or `redo`) and the version it took away (`BlobVersion::revert`,
  `BlobLogEntry::reverts`). The result is a verb's, with `changed.word` `reverted`, `undone`
  or `redone`, and `data` `{reverts: K}`.

The registry's `undo`, `redo` and `revert` rows are on the blob tier: a host's CLI runs them
through this call, and the tier-0 parity harness checks them.

**The undo stack** is read from the caller's own versions in `blob_verbs`, with no table of
its own, at most `undo_depth` kit-made versions back:

- a verb's, a batch's, a revert's or a redo's version can be undone;
- an `undo` takes its version off the stack and can be redone;
- any new change of theirs clears redo, a whole-file write and a restore included;
- with nothing to undo or redo, the call exits 1 with a `nothing_to_undo` or `nothing_to_redo`
  note, and writes nothing.

Whole-file writes and restores are never undo steps.

**Older kits:** a revert's `blob_verbs` row is record version 2. A kit before this one reads
it as a version with no verb, never as another verb.

### The verb log of a version

A file type can keep a **verb log** per version: the calls its verbs made the version with,
**with their arguments**, the nodes each read and wrote (by key), the version the caller read
(`base`) and the one the calls ran on. Enough to see exactly what an agent did, or to run it
again. `blob_verbs` keeps the verb's name only; the log is the rest, and since a call's arguments
can hold the doc's content (a layer's name, a value), the kit keeps it as it keeps content.

- **Opt-in per file type:** `BlobPack::keeps_verb_log()` (default `false`). A pack that keeps
  none has every log refused, and its store holds none.
- **Recorded by the pack, once the version is made:**
  `BlobSession::record_verb_log(conn, version, &VerbLog)`, with `ToolOutput::version_made()`'s
  version. Needs edit. Written once, in one transaction that checks the version is there
  (`StoreError::NoVersion`), isn't purged (`StoreError::PurgedVersion`), was made by a pack's
  verb, is the caller's own, and has no log yet (each `SessionError::BadEdit`); a log over
  `store::VERB_LOG_MAX_BYTES` (1 MiB) encoded, or with more than `store::VERB_LOG_CALLS_MAX`
  calls, is `SessionError::VerbTooLarge` (`MPC-E728`). Nothing is written on a refusal.
- **Read back:** `BlobSession::verb_log(conn, version)` gives a `VerbLogEntry` (`version`, the
  version's author as `agent`, by handle for an App viewer, and the `VerbLog`: `base`,
  `ran_on`, `calls`, each a `LoggedCall` with `argv`, `read` and `wrote`), or `None`. Needs
  history, as reading the version's bytes does.
- **Purge:** a purge of the version (`BlobSession::purge`, and a promoted doc's tier-0 purge)
  removes its log in the purge's own transaction, before the store file is rewritten: a purged
  version has no log, and the file holds none of its bytes. (`blob_verbs` stays with a purge;
  the log doesn't.)
- **Erasure:** a participant's erasure removes the logs of the versions they made or that were
  made on their behalf, in the erasure's own transaction, as it removes those versions' verbs
  and turns. A text doc promoted from tier 0 reaches its kept tier-0 history only with a tier-0
  purge, as for the versions' other data, and its erasure says so
  (`NotReached::Tier0History`).
- **Retention and delete:** a version retention deletes, and a deleted doc, take their logs.
- **At every open**, a log whose version is gone or purged is removed (what an older kit's
  retention, which doesn't know the table, leaves), and the store file is rewritten when one
  went.

**Store:** one additive per-doc table, `blob_verb_logs` `(doc, version)`, with no format bump,
on the terms of `blob_verbs`: created lazily by the first log recorded, so a store whose packs
keep none has no such table. **Older kits (N−1)** read and write such a store as before (they
record no logs), refuse its rewrite, and so a purge or an erasure, before changing anything
(`MPC-E502`, naming `blob_verb_logs`), and leave the rows of a doc they delete and of a version
their retention deletes; the next open here removes them.

### Tier 0 → text (v0.9.2)

A file refused as text once (mixed line endings, a NUL byte, too large) lives as a blob doc.
When it reads as text again, the host **promotes** it: the same key and doc id become a text
doc of a pack, and its tier-0 history is kept.

`SessionManager::promote_blob_file(pack, &key, path, root) -> (Arc<Session>, Promotion)`
(`promote_blob(pack, &key)` for a doc without a file). The host calls it when `open_file`
with a text pack says `PackMismatch { stored: "kit:blob" }` and the file now decodes. It is a
manager call with no participant, like `delete_doc`: the host checks its own rights first.

1. The blob doc is loaded and reconciled with its file (an outside save, such as the fix, is a
   version first) and written back, under the blob session's lock.
2. Every version is read and decoded by the pack, oldest first (a version over
   `disk_read_max_bytes` isn't read).
3. **Each version that decodes becomes a text version**, built as an import chain through the
   engine (no crafted bytes):
   - one change per version whose text differs from the one before (the first is
     `ChangeKind::Import`; then `Edit` for a write, `External` for an outside save, `Restore`
     of the text version for a restore of a version that became text, else `Edit`);
   - each change is by the version's **author**, at its **time**, with its `via` and
     `on_behalf_of`; blame, `log` and revert see them like any change (their revert records
     are diffs of the texts, like an outside edit's);
   - the version is cut at that change's position, with the blob version's time, author and
     **name**. Its reason is `Import` for the first, `External` for an outside save or a merge,
     `Idle` otherwise. A version whose text equals the one before (only its line endings or BOM
     changed) gets a version and no change;
   - an on-behalf version's **approval** moves to its change, in the state it was in
     (approved, declined or pending; a settled one doesn't count against the pending cap).
4. **Versions that don't decode stay as tier-0 versions, listed as the doc's tier-0
   history**: same ids, entries, bytes and approvals. So do purged versions (their entries
   only) and an on-behalf version with no text change (no change can carry its approval).
   They are not text versions: a text doc can't restore bytes that aren't text, and the
   text version list stays restorable. Keeping them as they were means nothing is converted
   or lost, and their ids, approvals and purge state carry over unchanged.
5. **One store transaction** (`DocStore::promote_blob_doc`) writes the text doc (metadata,
   clients, log, change summaries, revert records, approvals, versions, the sync state and
   a fresh hash key) and removes the blob doc's sync state and the rows of the versions that
   moved, releasing their blobs. A crash before it leaves the blob doc exactly as it was; after
   it, the doc is text. **No store-format change** (format 5): no new table or record version.
6. After the commit: the moved versions' blobs that nothing else uses are removed **at once**
   (`Promotion::blobs_removed`), so a later purge of the text can't miss their bytes. The blob
   session closes (later calls: `Unloaded`) and `AuditEvent::Promoted { key, connections,
   text_versions, changes, tier0_kept }` names the connections that were in it: tell those
   tabs to open the text doc. Then the text session opens on the file.

`Promotion { key, versions, changes, blobs_removed, connections }` lists every tier-0 version
and what it became (`Promoted`): `Text { version, seq, change, tier0_kept }`, `NonText { code }`
(the pack's reason: `mixed_line_endings`, `binary`, `not_utf8`, `too_large`; `unreadable` for a
damaged blob), or `Purged`.

**Errors** (nothing changed): `NotFound`; `PackMismatch` when the doc isn't a blob doc;
`Leased` while anyone holds the lease (break or wait for it); `Declined` when the current
version doesn't decode; `Disk` when the file can't be written back first; `NoBlobStore`. An
error opening the text session after the switch leaves the doc promoted: open it with
`open_file`.

**Rights** are per key, so they carry over as they are. **Purge** carries over: a purged
version stays purged (its entry in the tier-0 history) and nothing of it is imported.

**The tier-0 history** on the text `Session` (empty for a doc that was never tier 0):

| Call | Rights | What it does |
|---|---|---|
| `tier0_log(conn)` | history | the kept versions as `BlobLogEntry`s, oldest first (as the blob doc's `log`) |
| `read_tier0_version(conn, v)` | history | one kept version's bytes, streamed and verified (`PurgedVersion` once purged; `NoVersion` for one that became text: read it with `show`) |
| `set_tier0_approval(conn, v, state)` | the person | settle a kept on-behalf version's approval (the blob rule; `restore_to` is `None`: a text doc can't restore it) |
| `purge_tier0(conn, Option<v>)` | owner | purge one kept version, or all, as `BlobSession::purge` does (no version is current here) |

A text `purge` with `PurgeScope::History` purges the tier-0 history too. Other scopes don't
search it and say so with `NotReached::Tier0History(n)`.

**What changes for the history:**
- text retention applies to the imported versions from now on, by their original
  times (blob versions had none); named ones are kept;
- a text version holds the text, not the bytes: restoring one writes it in the doc's
  current format (line endings and BOM of the current version);
- conflict copies recorded on versions that moved are no longer tracked: their files stay
  where they are, and the kit's cleanup won't delete them.

An older build (v0.9.1) reads a promoted doc as a text doc and ignores its tier-0 rows;
deleting the doc there still releases their blobs (deletion erases every blob row of a doc).

### Text → tier 0

The mirror of [Tier 0 → text](#tier-0--text-v092). A pack can move a name to not-text: the
text pack sends CAD, BIM and circuit-board files (`.ifc`, `.step`, `.dxf`, the `.kicad_*`
files and others) to tier 0, because a whole-line merge of their lines can write duplicate ids
or leave references pointing at the wrong things. A doc already stored as live text under such
a name stays a text doc: `open_blob_file` on it is `PackMismatch { stored: <its text pack>,
pack: "kit:blob" }`, nothing changed. The host **demotes** it: the same key and doc id become a
tier-0 doc, its history kept in place.

`SessionManager::demote_text_file(pack, to, &key, path, root) -> (Arc<BlobSession>,
Demotion)` (`demote_text(pack, to, &key)` for a doc without a file). `pack` is the text doc's
pack (to load it when it isn't loaded), `to` the blob pack the tier-0 doc opens with
(`AnyFile` until the type has its own). A manager call with no participant, like
`delete_doc` and `promote_blob_file`: the host checks its own rights first.

**When to call it.** When the host routes a file to tier 0 and `open_blob_file` says
`PackMismatch` with `stored` a text pack's name (the pack moved the extension to not-text).
Call it once, then open the file at tier 0 as usual; a second call is a no-op
(`Demotion::already`). It replaces the interim rule (close, rekey the text doc aside, import
the file as a new tier-0 doc), which moved the history away from the file's key.

What it does, under the text session's lock, **never through the text doc's own disk path**
(that path merges an outside save by lines, the thing a demotion avoids):

1. **The live doc's final state** is rendered, as a write-back writes it. A change the file
   never got (not written back yet, or left by a process that stopped before its write-back) is
   in it.
2. **The file** is read once into the blob store and judged against the doc's sync point (the
   keyed hash of what the kit last wrote or read, or a write-back in flight): it holds the live
   state, or what the kit last synced, or else **another program saved it since**.
3. **Every text version becomes a tier-0 version** holding exactly the bytes its `file_at`
   gave (the pack's encoding of its content with the doc's codec settings), with its time,
   name and last author (`via: "live"`; the first is `Import`, an outside save's `External`,
   the rest `Write`). Then the live state becomes the next version (unless the last version
   holds it already): its author is the last change's.
4. **An outside save since the last sync** is not merged by lines: tier 0's keep-both rule.
   Its bytes become the current version (`kit:external`, `External`, the copy recorded), the
   live state stays as the version before it, and a **conflict copy** of the live state is
   written beside the file (or in `Host::conflict_dir`), named as tier 0 names one.
   `AuditEvent::BlobConflict` reports it, as for any conflicting save at tier 0.
5. **One store transaction** (`DocStore::demote_text_doc`) switches the doc: the metadata
   (`kit:blob`, no engine), the versions (after any tier-0 history the doc kept from an earlier
   promotion), the file's sync state, and the **live log**, while it erases the text doc's own
   rows (log, snapshot, clients, text versions, approvals, change summaries, revert records,
   sync replica, hash key; carriers and value references released). A process that stops before
   it leaves the text doc exactly as it was; after it, the doc is tier 0.
6. **The text session closes** with typed events: every roster subscription gets
   `RosterEvent::Closed { reason: "demoted" }` last, live claims end (`AuditEvent::ClaimEnded`,
   `left`), the host gets `AuditEvent::SessionClosed { reason: "demoted" }` and
   `AuditEvent::Demoted { key, connections, versions, changes, kept_both }`, change
   subscriptions end, and every later call on the old handle fails with
   `SessionError::Closed { reason: "demoted" }` (`MPC-E519`; `DEMOTED` is the reason's
   constant). Waiting outside-save notes go (they mean nothing at tier 0).
7. The blob session opens on the file and **writes the live state** when the file doesn't hold
   it yet (`Demotion::written`). A file that can't be written keeps the live state as the
   current version: the tier-0 session's write-back retries on `tick`, as for any tier-0
   version the file never got. Later opens are tier 0; a text open is `PackMismatch {
   stored: "kit:blob" }`.

`Demotion { key, already, versions, live, current, changes, kept_both, conflict_copy, written,
connections }`: `versions` maps each text version to the tier-0 version it became, `live` is
the version holding the live state, `current` the current one (`live`, or the outside save's),
`conflict_copy` the copy's path (when `kept_both` and it was written).

**What the host shows.**
- To the people and agents who were in the doc (`Demoted.connections`): the file now opens
  the non-live way (versions, a lease, keep-both on clashing saves); reopen it at tier 0.
- `kept_both`: the same notice as any tier-0 conflict, naming the conflict copy that holds the
  live state, and that the file is the other program's save.
- Nothing else changes for the file's history: its versions read as tier-0 versions (`log`,
  `read_version`, `file_at_to`, `restore`), and the change log stays readable:

| Call | Rights | What it does |
|---|---|---|
| `BlobSession::live_log(conn)` | history | the text doc's changes as its `log` listed them (`LogItem::Change`, newest first): seq, kind, author, via, time, for whom, lines added and removed, turn, pack verb, approval state. Empty for a doc never demoted |

**What isn't kept.** Content between versions (the log's updates: a version holds the file as
it was when cut, and text versions are cut by time, not per change), blame, revert records and
undo. Pending approvals stay readable in the live log; they can't be settled any more (the
person restores a version instead). Person-writer leases end with the session.

**Errors** (nothing changed): `NotFound`; `PackMismatch` when the doc's pack isn't `pack`;
`Declined { code: "not_text" }` (`MPC-E407`) for a structured doc or a pack that keeps a
carrier (only a plain text doc becomes tier 0 this way); `Declined { code: "too_large" }`
when the file is over the blob limit; `Declined { code: "hard_linked" }` (`MPC-E412`);
`BadPath` from `demote_text` for a doc that lives in a file; `NoBlobStore`; a disk, blob or
store error.

**Erasure and purge.** The tier-0 versions are purged as any (`BlobSession::purge`; the whole
history is every version but the current, its blobs removed at once, the store file
rewritten, which also drops the bytes of the text rows the demotion erased). Participant
erasure (`BlobSession::erase_participant`) renames the erased pid in the live log too (author,
for whom, the approval's names) and drops the turn and verb of their changes, as a text doc's
erasure does; a pseudonym the live log already names is refused. A live-log row holds no
content. A text purge with a participant scope reaches the live log too (a doc demoted, then
promoted again).

**Store.** One additive per-doc table, `demoted_changes` (`(doc, n)` → a change summary and its
approval record), **without a format bump**, on the terms of `change_turns`: created lazily by
the first demotion, erased with its doc, copied by `rewrite_file`, swept at open when an older
kit deleted its doc. A doc demoted, promoted and demoted again keeps both runs (`n` counts on).

**An older kit (N−1, v0.16.0 and before)** has no demotion and doesn't know the table. It opens
a demoted doc as the tier-0 doc it is: every version, its bytes and the current one read as
this kit wrote them (never a misreading), without the live log. It refuses a rewrite, and so a
purge or an erasure, before changing anything (`StoreError::NewerData { table:
"demoted_changes" }`, `MPC-E502`), and its doc delete leaves the live-log rows, which this
kit's next open removes. A text open there is `PackMismatch { stored: "kit:blob" }`.
`tools/n1/n1.sh layout-demote` / `node-demote` runs both ways.

### Switching a doc's engine

A stored text doc can move between **the standard engine** (Yrs) and **the native engine** (a
Beta, feature `native`), keeping its id, its key, its hash key, its codec and its history. Four
manager calls and one read, each with no participant, like `demote_text_file` and `delete_doc`.
**The kit doesn't check who asks: the host checks the owner** first. The acting pid (`by`) is
for attribution and audit only.

- `switch_to_standard(pack, &key, by, &SwitchOptions) -> Switched`: to the standard engine.
  Never gated by the Beta, so turning the Beta off never strands a doc.
- `switch_to_native(pack, &key, by, &SwitchOptions) -> Switched`: to the native engine.
  Refused `MPC-E196` while `Config::native_beta` is off (always, on a build without the native
  engine), `MPC-E162` for a doc
  with a structured root, `MPC-E909` when its live text is over the native engine's cap,
  `MPCE-E566` without the doc's keys. Each refusal changes nothing.
- `confirm_switch(&key, by) -> Confirmed`: drops the old engine's copy. Needs no load and no
  keys, and works on a doc edited since the switch (a host may confirm on its own policy; the
  kit never confirms by itself).
- `revert_switch(pack, &key, by) -> Reverted`: puts the doc back on its old engine.
- `engine_info(&key) -> EngineInfo` (no load) and `pending_switches() -> Vec<DocKey>` (for
  Settings, and for the rollback runbook: confirm or revert every pending switch before going
  back to an older release).

A doc on the engine asked for already is a no-op (`Switched::already`). A tier-0 doc, a
structured doc or a pack with a carrier is declined `not_text`, as a demotion is.

**Locked, not live.** The switch runs under the doc's session lock, held from its first check
until the switch is verified; it never holds the pool's lock while it works, so other docs are
unaffected. A person's or an agent's call on the doc waits on the lock, as it waits for a purge.
On success the doc's session closes, and everyone rejoins on the new engine: every roster
subscription gets `RosterEvent::Closed { reason: "engine_switched" }` last (`ENGINE_SWITCHED`),
claims end `left`, the host gets `AuditEvent::SessionClosed` and `AuditEvent::EngineSwitched {
key, from, to, by, connections }`, and later calls on the old handle fail with
`SessionError::Closed { reason: "engine_switched" }` (`MPC-E519`, exit 1: rejoin). On a refusal
nothing closes: the only thing people saw was a pause. `Switched::lock_ms` reports how long the
lock was held. `write --base V` with V the head at the switch still merges after the rejoin (the
switch cuts a version at the head); an older base that isn't a version is `MPC-E112`, as after
any reload. Busy (`MPC-E191`, exit 1: retry, nothing changed and nothing closed): another live
instance holds the native doc (its cut or purge may be running there), or the file can't be
written at the doc's head.

**What a switch does, in order:**

1. The checks above, and none pending (`MPC-E193`: confirm or revert the last switch first).
   Every check that needs no keys comes first; the doc's keys are asked last.
2. An outside save waiting is taken in (an ordinary change by `kit:external`).
3. The doc is rebuilt on the other engine from its live text, run by run, each source writer's
   runs by a fresh writer of the same person, so blame still tells the authors apart. The text
   and the file are checked on a decode of exactly the state about to be written (`MPC-E192`
   on a difference, nothing written).
4. The live text is written back so the file is synced at the head, and a barrier makes every
   change before the switch durable.
5. One store transaction cuts a version at the head (named "Before the engine switch"; it stays
   on a revert and after a confirm), keeps the old engine's rows byte for byte as the **old
   copy**, writes the new engine's rows and stamp, and marks the switch pending, not yet
   verified.
6. The rows are read back by key, byte for byte, and the doc is loaded through the ordinary load
   and compared with the doc before: every root's text, the file, blame's porcelain, the log,
   the versions, the approvals and the next position (the head plus one). A difference restores
   the old copy byte for byte and refuses `MPC-E192` with the check's name in `details.check`;
   the doc stays on its old engine, its session open. Otherwise the switch is marked verified
   and the session closes.

A refused switch, confirm or revert writes nothing to the store file, except an outside save
step 2 took in (an ordinary change, not the switch's). On a store with no native doc yet, a
switch to the native engine makes the store's salt (the value a doc's native id, and so its
keys, derive from) in memory, asks the host for the doc's keys under it, and writes it in the
switch's own transaction; if another path wrote a salt meanwhile, the switch is refused busy
(`MPC-E191`, "the store's native id salt was made meanwhile; retry"), nothing written, and the
retry uses that salt. A revert back to the native engine asks for the doc's keys before anything
else, and checks its carry before the write-back.

An open that finds a switch not yet verified (a stop between steps 5 and 6) restores the old
copy before it serves the doc, through the revert path below, so no edit made since is lost
(`AuditEvent::EngineSwitchReverted` with `by` the kit's own `kit:switch-restore`).

**What's kept, what's rebuilt, what's lost.**

- Kept, byte for byte: the doc's id, key and hash key, its pack and codec, every version,
  change summary, approval, turn, verb and author-kind row, and its client rows (the switch adds
  fresh ones beside them). The native doc id a host's keys are derived from is the store's salt and the
  doc's id, so a doc switched back to the native engine runs under the same keys.
- Rebuilt for the live text: the engine state (a snapshot at the head on the standard engine;
  a checkpoint and one log row at the head on the native engine, copying the head change's
  author, writer, surface and time), blame's index, the restore roots and the revert records'
  roots, the disk sync's state at the head. **Revert roots are mapped, not cleared:** text
  deleted before the switch gets a stand-in on a fresh writer of the same person, with the
  same change, so a later revert by change id acts as it would have on the old engine. Only a
  hunk a purge redacted keeps no roots.
- Lost, as on any close of a session: undo and redo stacks, presence, carets, claims, the
  read-base cache and the recent-authors tail. After a confirm, the old engine's own bytes per
  change are gone too. Neither was ever a user-facing read.

**The old copy.** Kept in one additive per-doc table, `engine_switch`, created by the first
switch and deleted with its last row, so a store with no pending switch has none. While a switch
is pending, edits, verbs, reads, outside saves and cuts run as usual on the new engine.

- `confirm_switch` drops the old copy in one transaction (a no-op, `already`, with none).
- `revert_switch` puts it back: byte for byte when nothing changed since the switch; otherwise
  with the changes made since **carried** onto it by the same rebuild a switch uses (the text
  current, its blame kept, the changes' summaries kept). It keeps the switch's guarantee: the
  carry is checked on a decode first, and after its one transaction (which keeps the rows it
  replaced beside the old copy) the rows are read back and the doc is loaded and checked
  against the doc as it was before the revert. A difference undoes the revert (`MPC-E192`; the
  doc still switched, its old copy still parked). Then its session closes as a switch's does,
  and `AuditEvent::EngineSwitchReverted { key, by, carried_changes }`. With nothing pending:
  `MPC-E194`. An old copy on the native engine on a build without it: `MPC-E195` (confirm it
  there instead).
- A demotion or a second switch while one is pending is refused `MPC-E193`.
- **Every erasure drops the old copy first**, in its own transaction, and reports it
  (`PurgeCounts::old_copy_dropped`): a purge, a participant's erasure, deleting the doc or its
  space. An erasure must reach every copy, and the old copy holds content and author names.

**An older kit (N−1, v0.24.0, no native engine).** A doc switched to the standard engine and
confirmed opens there as any doc. While a switch is pending, v0.24.0 opens, reads, edits and
blames the doc, and refuses a purge or rewrite of the store before anything changes
(`StoreError::NewerData { table: "engine_switch" }`, `MPC-E502`); back on this kit, a revert
carries the edits it made. A doc switched to the native engine is refused there, that doc alone
(`MPC-E169`).

## Store: history tables

Seven tables beside the log, created on open: `changes` (summary and hunk shape per change;
`DocStore::change`, `scan_changes`), `change_clocks` (the engine clocks each change's
inserted text occupies: blame's index, v0.3.0), `provenance` (store format 5: for each run of
elements an undo, redo or revert put back, the root it restores; element IDs only, written
in the change's own transaction, left alone by a purge), `reverts` (revert records; version
2 adds each hunk's roots), `revert_index`, `revert_carry`, `revert_stats`; plus
`DocStore::version_infos` (version headers without content). **Store format 5** (reads 4;
**no downgrade**): a format-4 store is stamped 5 in place on open (the `provenance` table is
created; nothing is backfilled, since every element made before is its own root); a
format-4 build refuses a format-5 store with `StoreError::Newer { found: 5 }`. Content lives
only in `reverts` (and versions, the log, snapshots and the sync replica); a purge redacts them
all ([Erasure](#erasure)). Changes made before these tables existed have no summary or record
(`revert` says too old).
Deleting a doc erases its rows here too ([Deleting docs](#deleting-docs)).

## Structured docs (kit v0.10.0)

The grid's rules (the model, verbs, exits and the outside save's merge) are the CSV pack's;
this section states the ones the kit carries out.

A pack whose schema has structured roots (MovableList, Map: a grid, `table::ROOTS`) opens
like a text pack. What differs (`session/live/grid.rs`, `store/structured.rs`):

- **Edits** are ops by key: `Session::edit_ops(conn, edits, &EditOptions)` and
  `edit_ops_with(conn, &opts, |view| edits)` (a `View`: the doc by key, deleted rows where
  they sit). One change, attributed, under the lock, version guard and rate limit, as text
  edits. `ChangeEvent::applied` carries the applied stream; `ReadResult::content`
  every root; `EditResult::elems` the counts and `::hidden` the cells written into deleted
  rows, with who deleted the row (also on the event, for the deleter). A change edits text
  roots or structured roots, never both.
- **Agents need a base**: without `EditOptions::base` or `if_version`, an agent's
  structured edit is `NeedsBase` (exit 2). `base(V)` refuses (`FacetConflict`, exit 1,
  nothing applied) only when a facet the edit touches (per op: a key's value; an insert's
  anchor; a moved, deleted or restored element's position and existence; a row delete's
  hidden cells) was written after V by someone else, judged by **write identity** from
  `elem_writes`; a write with no identity counts as someone else's. A table's key
  counters (`meta.next_row`, `next_col`) are no facet: they are bookkeeping, and minting never
  reuses a key whatever they say, so two inserts don't conflict on them. People need no
  base. Facets a verb wants checked beyond its ops (a sort's every row) are the verb's to
  add.
- **Size limits** (`Config::grid_max_cells` 25,000 present cells, live or
  hidden, `grid_max_cols` 1,024, and `grid_max_rows` 100,000 rows, live or deleted, blank
  ones included: a blank row holds no cell, so the cell limit doesn't bound the rows, and
  every render and reconcile is linear in them): a change that would grow a table past one is
  `AtLimit` (exit 2: "this table is at its size limit (… cells, deleted rows included); the
  owner can free space with `rows drop-deleted`"); a change that doesn't grow it always
  passes, so nothing is ever trapped or dropped. An import over a limit is declined
  `too_large`; an outside save over it declines the file (it is never written).
- **The keyed size limit** (a keyed doc that isn't a table: a deck, a board, a timeline):
  its elements and fields, every list root's elements (live or deleted, until dropped) plus
  every map root's entries. An import over it is declined `live_too_large` (`MPC-E415`,
  exit 4): the file isn't live and the host opens it at tier 0 (or 0.5, where its type merges
  whole files). A change that would grow the doc past it is `SessionError::KeyedAtLimit`
  (`MPC-E822` `keyed_at_limit`, exit 2: "this doc is at its live size limit (…)"), and one
  that doesn't grow it always passes. An outside save over it declines the file
  (`live_too_large`; it is never written). Every limit up to `usize::MAX` is compared
  exactly: `usize::MAX` is no limit.
- **The limit per file type.** The host owns the limits; the kit only reads them. File types
  differ a lot (a timeline's measured 2,000-item shape holds about 25,000 elements and fields,
  a board's notes far fewer), so a doc's limit is (`Config::keyed_limit(pack)` says which,
  for a host to show):
  1. **the host's limit for the type**, `Config::keyed_max_entries_by_pack`, keyed by the
     pack's name (its schema's `name`, the one stamped on each stored doc), whatever it is,
     above the host-wide limit too;
  2. else **the pack's recommended default**, `Pack::keyed_entries_default()` (default
     `None`), which a pack sets from a measurement of its own shapes, when it is **below** the
     host-wide limit: a pack may lower the limit, never raise it;
  3. else **the host-wide limit**, `Config::keyed_max_entries` (default 25,000, the CSV grid's
     measured cap), a pack's default at or above it included.

  So the effective limit is the host's per-type limit if set, else the lower of the pack's
  default and the host-wide limit. A type that needs more than the host-wide limit (a
  timeline at about 25,000) gets it only when the host sets it for that type. The limit is
  read at every import, change and outside save, so a host's change applies to a doc's next
  change. Both
  refusals name the limit that applied and where it came from in their details: `limit`, and
  `limit_source`, one of `host_per_pack`, `pack_default`, `host_wide`
  (`LimitSource::as_str`). `MPC-E822`'s details keep `what` (`elements and fields`) and
  `would_be`; `MPC-E415`'s message names the limit in words ("past the live limit (6 elements
  and fields; the host's limit for this file type)"), and its details read it back. Nothing
  changes for a host that sets no per-type limit and a pack that recommends none: the
  host-wide limit applies, as before.
- **`Session::drop_deleted`** (`rows drop-deleted`, owner only; others `Forbidden {
  need: Owner }`, exit 3): removes deleted rows and columns with their cells, names and
  quote exceptions from the live sheet (`ListOp::Drop`, map deletes) as one attributed
  change, audited (`AuditEvent::DroppedDeleted`, counts only). Not erasure: versions and
  records keep them, and a version restore brings them back under their keys.
- **History**: typed versions (with the codec settings); `restore` by identity (revive,
  delete, re-insert keys dropped since, the minimal moves as forward chains, then sets; a
  table's key counters never go back); `revert` from the record by key (a delete comes back
  by restore; an insert, restore, move or set is undone unless someone else wrote that
  facet since: a conflict, `--partial` applies the rest; a dropped element can't come
  back); `blame_elem` / `blame_cell` (a value put back by a revert blames its original
  write, with `restored_by`); `show_content`. Agent version cuts count rows
  (`Config::agent_version_elems`). Purge of structured docs is refused plainly
  until a later release.
- **Undo, redo and revert by element** (`docs/SPEC-UNDO.md` v1.10 §6a): a stack entry
  is a change, and undo, redo and revert each reverse a change's record by key
  (`session/live/grid_undo.rs`). Per op, newest first, each judged on what the earlier
  ones leave: `already` when the live facet already equals what the inverse would write
  (nothing applied, never a conflict, never redone); a conflict when the facet's holder,
  resolved through `restores_write`, isn't the change's own write, resolved (the caller's
  own later write included), or the element was dropped; else the inverse (a delete comes
  back by undelete, under its key, with its hidden cells), recording the write it puts
  back on every facet. A header switch is one region. `drop-deleted` is on no stack. The
  modes (`--steps N`, `--partial`, `--drop`, `--for`) are as for text. The oracle is
  `spec_undo::grid`; `crates/spec-undo/tests/grid_traces.rs` compares it with the kit
  after every step.
- **Files**: `Pack::reconcile(synced, bytes, codec)` aligns the file's new bytes to the doc
  as the file last held it (its key counters raised to the live doc's), and the edits apply
  **by key** to the live doc and the replica, so changes the file never got are kept;
  `Pack::line_map` gives rendered line → row. Defaults: the text diff, or for a table
  `table::reconcile` / `Table::line_map`. `write_base_grid(conn, V, body, opts)` is
  `table::merge3` over the body aligned to V and the live table; each `GridConflict` adds
  who last wrote the region, its live index and its rendered lines.
- **Tables and the codec's rules:** the header line is written only when the header
  is on and the table has a live row or a name on a live column (`Table::header_renders`,
  the CSV codec's rule): a header-on table with neither renders as an empty file, and a lone
  blank line is no header (an import reads it header off; an outside save of one blank line
  to a header-on table switches the header off). The aligner keeps a row's key by position
  when it is in its unchanged slot (a run of new rows between the same two kept rows as an
  equal run of old rows: a blank line edited, a one-column cell edited); a row moved and
  rewritten is still a new row. `header on|off` never changes the rendering
  (`Table::set_header`, the default of `Pack::set_header`): `off` where no header line is
  written only changes the setting; `on` where the only live row is blank is refused
  (`TableError::HeaderOnlyRowBlank`, exit 2 at the verb, nothing applied). An edit closure
  reads the doc's codec settings from its view (`View::codec`, `VerbCtx::codec`); a pack's
  line map gives a line of the codec's own (`sep=;`) to `LineOwner::Preamble`, no row's
  (`LN` on it is exit 4, `--ids` prints `preamble`).
- **The value limit** is `Config::grid_max_value_len` (default 64 KiB,
  `table::DEFAULT_MAX_VALUE_LEN`; raise or lower it): a change that writes a longer cell
  value or column name is `AtLimit { what: "value bytes" }` (exit 2), raw ops included; the
  table of a view the session hands out carries the limit (`Table::max_value`), so a closure's
  table ops refuse the same; an import holding a longer value is declined `too_large`, and
  so is an outside save (the aligner reads the file under the knob).
- **An outside save that changes only the codec settings** (a re-save with a BOM, CRLF or
  another delimiter; the content the same) is an attributed outside change, never silent:
  a version (reason `External`, by `EXTERNAL_PID`) holds the new settings; the doc's log and
  version don't move (no change record without an engine update). `log` lists it as
  `LogItem::Settings { version, description }` and `Session::settings_change(conn, vid)`
  gives `show`'s note, both described when read by `Pack::describe_codec_change(old, new)`
  (default "codec settings changed") against the version before; `AuditEvent::
  OutsideSettings { key, version, description }` tells the host, and
  `Session::subscribe_settings(conn)` delivers a `SettingsChanged` (the unchanged doc
  version, the settings version, the new codec settings, the description): a distinct event,
  not a `ChangeEvent`, since a re-save that moves no content has no change record and so no
  new version (a replica following changes by version would take a repeated one as seen).
  Packs' tests build in-memory docs as an import does with
  `session::test_support::import_edits` (feature `test-support`).
- **`Session::audit`**: the lost-edit audit's grid form: the log replays to the
  live doc; every `elem_writes` row is the doc's winner (else a dropped or silent write; a
  live element that isn't is lost); every element and key the doc holds was acknowledged;
  every structured op in the revert window is in the index or superseded; a clean synced
  file holds the rendering.

**Store format 6, lazily**: typed versions (record 3), revert records 3
(ops by key, with each facet's previous holder), change records 2 (element counts) and the
`elem_writes` table appear only with a structured doc. A store is stamped 6 in the
transaction that writes its first one; a store that never holds one stays at 5
(`STORE_FORMAT_BASE`) byte for byte, so v0.9.x reads and writes it as before (checked by a
v0.9.2 build on a store this build used). A format-5 build refuses a format-6 store with
one line: `store is format 6; this build reads up to 5`.

**Store format 8, the required-features word** (`store/features.rs`;
`docs/design/version-storage-r2.md`, section 10): the store's `meta` holds a word of required
features, `chunked` (bit 0: the store holds chunked versions) and `native` (bit 1: it holds
engine stores). At open, before anything reads or writes the store, a word naming a bit this
build doesn't know is refused by name (`UnknownFeatures`, `MPC-E502`), a format-8 store
without its word or a word below format 8 is damage (`MPC-E503`), and the `native` bit is
checked against the store's engine stores both ways, by their rows: the bit with no engine
store is refused (`NativeWithoutEngine`, `MPC-E502`), engine records without the bit are
damage (`MPC-E503`). **A store holding native docs opens on a build without the native
engine**: it refuses those docs one by one (`MPC-E169`, above) and serves the rest, and a
rewrite (a purge's, a compaction's, a host's) copies the engine store's tables
(`native_records`, `native_gens`, `native_nonces`) through byte for byte. A table it doesn't
know is still refused, never dropped (`NewerData`). **The bit is cleared by the transaction that removes the store's last engine store** (the last
native doc's delete, a space's delete, a demotion), and the format stays 8. **Format 7 is retired, never written**: a store stamped 7 is
refused at open (`NeverWritten`, `MPC-E503`), its bytes unchanged. This build writes format 8
(`STORE_FORMAT_CHUNKED`): a store's first chunked version stamps it, in its own transaction
([Chunked versions](#chunked-versions)); a structured doc still stamps 6
(`STORE_FORMAT_STRUCTURED`), and a format-8 store keeps 8. `STORE_FORMAT` stays 6, the format
a store with no opt-in feature is stamped; `STORE_FORMAT_READ` (8) is the highest this build
reads, and the one a host's "reads up to" message names. A format-8 store opens, is swept
and is rewritten (its word with it) as any store this build writes. Kits v0.14.0 to v0.18.0
refuse a format-8 store at open with one line: `store is format 8; this build reads up to 7`;
v0.19.0 and later read it.

### The version an app opened (`note_opened`)

An outside save is merged from what the file last held. After the kit has written the file (an
agent's change), an app that never re-read it saves a buffer made **before** that write, and a
merge from the file's content would read the save as the person undoing the kit's change; so
the kit keeps both (blob and keyed docs) or the change goes (text and grid docs). A host that
knows what the app opened says so, and the save then merges from that version.

- **`note_opened(conn, at) -> Opened`**, on `Session` and `BlobSession`, needs edit:
  - `OpenedAt::FileNow`, the usual call, right before the app reads the file: the kit checks the
    file first (an outside save it hasn't seen is taken in), writes back what the file doesn't
    hold yet, and pins the version the file holds. It then **holds its write-backs** to the file
    for `Config::opened_hold_ms` (default 10 s; 0: no hold), until the first outside save at
    most, so the app reads the pinned version; edits stay live meanwhile, and a purge doesn't
    wait.
  - `OpenedAt::Version(v)`: a version the host handed the app (a live doc's change seq, a blob
    doc's version id).
  - Refused, nothing noted: a doc with no file, or whose file is missing (`MPC-E182
    opened_no_file`, exit 2); a version the doc never had (`MPC-E180 opened_version_unknown`,
    exit 4); one the kit doesn't hold, purged or not kept (`MPC-E181 opened_version_gone`, exit 8).
- **One pin per doc**; a later call replaces it. **An outside save taken in moves it** to the
  save's version (`OpenedVia::OutsideSave`): the app's buffer is its own save now.
  `clear_opened(conn)` drops it (the app was closed). `opened()` reads it.
  Events: `AuditEvent::OpenedNoted`, `AuditEvent::OpenedDropped` (`cleared`, `replaced`,
  `not_held`).
- **Kept with the doc's sync state** (slot 3 of the doc's sync rows), so a restart and a store
  rewrite keep it. A kit that doesn't know it carries it through a rewrite, erases it with the
  doc and drops it on a tier change. A live doc keeps a stored version at the pinned seq.
  **Checked at every use**: the version must still be held (not purged; a blob doc's, the same
  blob), or the pin is dropped and the save is merged as with none.
- **What a pin changes:**
  - a blob doc: a save is a conflict only when the doc moved past the pinned version, and the
    pack merges it from that version (`BlobPack::merge3_known`, `SaveBase::Opened`; its default
    is `merge3_bytes` on that base), even where the kit wrote the file since the last outside
    save and keeps both with no pin;
  - a text doc: the line merge's base is the pinned version's text;
  - a grid: `table::merge3_outside_text`'s base is the pinned version's table;
  - a keyed doc that isn't a table: the save is reconciled against the pinned version, and
    each of its changes is **merged field by field** onto the live doc: kept where the live doc
    still holds the opened value, skipped where it already holds the save's, and a **clash**
    otherwise (a field both changed differently; an insert under a key the live doc already
    holds; an element deleted or moved that the kit changed or moved since; a restore or a
    drop). The kept changes apply by key once the pack accepts the merged doc
    (`Pack::check_merged_view`, whose **default refuses**: a keyed pack opts in by checking its
    own rules). A clash or a refusal keeps both, as with no pin.
  - **With no pin, nothing changes**, on any kind of doc.
- **A save's own stamp comes first.** A blob pack whose format stamps its saves
  (`BlobPack::save_lineage` -> `Lineage { this, made_on }`, default none) lets the kit find the
  version a save was made on among the doc's latest `LINEAGE_VERSIONS_READ` (32): that version
  is the save's base (`SaveBase::Stamped`), ahead of a pin. A stamp naming none of them is
  another writer's line, and the save keeps both, pin or not.
- **One writer at a time.** A pin says what one app opened. With two writers outside the kit
  (two machines, a sync client bringing back an older copy, two apps open on one file), a save
  from the other, made on another version, merges from the pinned one: as if that person undid
  the other's changes. That is what a plain folder does too (the older save wins). With no pin
  the kit never merges on such an assumption.

### Outside saves on a keyed doc that isn't a table: keep both over a kit write

A keyed doc that isn't a table (a deck, a board) has no merge of its own: an outside save is
reconciled by the pack (`Pack::reconcile`) and applied by key onto the live doc. When the kit
wrote the file since the last outside save, an app that opened it before that write may be
saving over it, and nothing says which, so a save that differs **keeps both**, the rule tier 0
took in v0.14.0: the save becomes the live doc (the external participant's change, as
before), and the kit's version (the live doc before the save) is kept as a version (a
"before external edit" one is cut unless a version holds it) and as a conflict copy beside
the file or in `Host::conflict_dir`'s folder, named by `Host::conflict_copy_name`, else the
kit's default, after the last writer of the kit's version. The session returns
`DiskCheck::Conflict { version, kept, copy }` and emits `AuditEvent::ExternalEdit` and one
`AuditEvent::BlobConflict { current, kept, copy, lease_holder: None }`.

"The kit wrote the file since the last outside save" is what the session saw once it synced
the file (a write-back sets it, an outside save taken in clears it), and before that it is
read from the store: the change at the sync point (`synced_seq`) is the kit's, any change but
an outside save or the import (a sync point with no change record left counts as the kit's).
So a restart between the kit's write and the save changes nothing.

**A save on unwritten changes keeps both too:** when the doc holds changes the file doesn't (its
version past the sync point, after the usual re-sync check: inside the quiet time, while the file
was missing or declined, or after the process stopped before the write-back), a save that changes
the content keeps both by the same rule. The save becomes the live doc **exactly**: the doc is moved
to the synced state with the save's edits, by identity (units only the live doc has are deleted, the
save's are inserted, values set), so a save is never merged by key with unwritten changes. Such a
merge could give a save's new unit a key a live insert already took (the pack mints from the
replica), leave a state the pack's own rules forbid (overlapping clips, duplicate names) that it
never saw, and override a live value with no copy or note. The doc then holds the file, and nothing
is written. A save whose content is the synced state's (other bytes, the same content) changes
nothing, as before.

Before v0.17.0 a save taken in while the doc held changes the file didn't was merged by key and
followed by the kit's write of the merge, whose `External` version names `kit:merge` (`MERGE_PID`)
among its authors besides `kit:external`; the store check still reads a sync point at such a save
(in a store from an older kit) as the kit's write. Whatever the store can't say (no change record at
the sync point, or an outside save with no version left) reads as the kit's write too: keep both.
One noisy case: after a restart, a re-save of the kit's content in other bytes still reads as the
kit's write (the app's next differing save keeps both: an extra copy, never a loss). The format is
unchanged: a previous release reads the extra author as an author, and its outside saves on such
docs apply as they always did there. With no kit write since the last outside save the save applies
as before, a save of exactly what the kit wrote is nothing (`Unchanged`, or `OwnWrite` for an older
write), and tables keep their three-way merge (below).

Each copy is recorded in the store (`live_copies`, keyed by the doc and the save's version:
the copy's path relative to the file's folder, the kept version, when; an additive table
created with the first copy, without a format bump), and the manager's `tick` removes it
after `Config::conflict_copy_keep_ms` on tier 0's terms: only while it is a regular
file holding exactly the pack's rendering of its kept version, never a copy a person edited,
nor one whose kept or saved version is named, purged or gone (`TickReport::
conflict_copies_removed`). A record whose copy is gone is forgotten. A previous release reads
and writes a store with the table, never removes these copies, refuses a rewrite (and so a
purge) naming it (`MPC-E502`), and leaves a deleted doc's rows, which the next open here
removes. `DocStore::live_copies` lists a doc's records.

A **purge** of such a doc reaches its copies as tier 0's purge does (`live/copies.rs`): before
the store changes it renders each recorded copy's kept version; after, a copy still holding
exactly that rendering, when the purge changed the version (content redacted or gone), is
deleted with its record (`PurgeCounts::conflict_copies`); a copy holding anything else (a
person edited it, or it can't be read) is left and reported (`NotReached::ConflictCopies`),
since it may hold erased content the kit can't vouch for; one the purge didn't touch stays.
Without the file's folder, recorded copies are `NotReached::File`.

### Outside saves on a grid, beside v0.9.7's line-by-line rule (Option B)

v0.9.7 merges a text doc's outside save line by line (`text::merge::merge3_keep_both`). A
grid's outside save is the keyed three-way merge (`table::merge3_outside`).
Reviewed at the grid line's merge with v0.9.7:

- **The same:** the save is merged three-way against the **live** doc (dirty or not), with
  the disk replica as the base (the doc itself whenever it renders the synced bytes: the one
  change-counter marker, `synced_seq == version`, shared with text), never against a stale
  replica. Only what differs is applied: a text save's hunks are trimmed to the characters
  they change (then widened by D1); a grid save writes only the elements it changes, by key,
  so every cell it didn't touch keeps its author. A row one side deleted and the other left
  untouched stays deleted (never brought back); a row the live doc deleted and the file
  edited comes back (restored, with the file's change), as an edited line does. A row is a
  record: nothing is joined to the next one. An earlier write of the kit's coming back after
  a person's save is their edit, as for text (v0.9.5's echo rule).
- **Different by design: two people's changes to one line.** Text never splices one line:
  where both changed it, both versions are kept, each a line of its own. A grid merges the
  different cells of one row (cells have identity), and where both changed **one cell** the
  file wins (the later write) and the live value is kept: in the version cut before the
  save, a heads-up note to its author (`NoteKind::Overwritten`) and
  `AuditEvent::OutsideOverride`. A cell is a register: it can't hold both.
- **The one deliberate difference in ordering:** at a gap where both sides inserted, text
  puts the **live** lines first; a grid puts the **file's** rows first (they land right after
  their left neighbour in the file: the CHANGELOG's grid gap rule, 5c64fc6). Both are
  deterministic; the grid's order is the one the kit's model and the engine's grid model use.
- **A known limit of grid undo:** an undo of a row or column delete doesn't check for another
  writer's delete of the same element: it restores the element unless it is already live, and
  says nothing. A later step of the structured-live work changes this: such an undo will leave
  the element hidden and report a conflict note. No host runs grids today.

## Blob references

A structured doc can name a blob in a value, and the blob stays while any record of the doc
names it (`store/blob_refs.rs`, `session/live/blob_refs.rs`). Generic and engine-neutral: nothing
here reads the engine's state or writes to the wire.

- **What counts.** A pack declares the roots: `Pack::blob_ref_roots()`, default none. In them, a
  list or map value that is **exactly** `blob:<64 lowercase hex>` (`BlobId::to_ref`,
  `BlobId::parse_ref`) names that blob of the doc's space. A value that merely contains that text,
  another case, or a value in any other root is ordinary text. A pack that declares none has no
  rows and no table.
- **Where the reference is taken.** In the transaction of the change that names it
  (`put_changes`, from the change's stored op values, so every path that records a change is
  covered). One row in `doc_blob_refs`, `(doc, blob hex)` → the space number, and **one count on
  the blob's `blobs.refs`** per doc and blob, however many values name it.
- **How long it holds.** While any record names the blob: the live doc (hidden elements too), a
  version, a revert record. Overwriting a value or a record leaving retention releases nothing.
  **Known growth:** a blob replaced many times stays until a purge or the doc's delete, even once
  thinning has dropped the last version naming it. Only those two release.
- **Purge.** Recomputed in the purge's transaction, from the versions and records left and the
  live doc, so a record an older kit wrote counts as any other. A blob nothing names loses its row
  (the id is a digest of the content, and the rewrite then leaves no byte of it) and the doc's
  count. Nothing else referencing it, its bytes go **at once**, as a tier-0 version's do
  (`counts.blobs_removed`). Another doc or `retain` still holding it, it stays and is reported
  (`NotReached::SharedBlobs(n)`). A session with no blob store can't remove it: that's
  `NotReached::LeftForBlobGc(n)`, and `gc()` takes it after its grace.
- **Delete.** A doc delete gives every count back and erases the rows
  ([Deleting docs](#deleting-docs)). A rewrite copies them.
- **Refused.** A connection's edit (`edit_ops`, `edit_ops_with`, a pack's structured verb) writing
  a value that names a blob the doc's space doesn't hold: `SessionError::BlobRefUnknown`,
  `MPC-E720` `blob_ref_unknown`, exit 4, nothing applied. Checked before anything applies, and
  again in the change's transaction, since blob GC runs outside the session's lock. Overwriting or
  deleting such a value isn't refused.
- **Never refused, and visible.** An import, an outside save, an undo, a redo, a revert or a
  version restore can bring in a name with no blob behind it, and a value stays as it is. The doc
  gets a row with no count, and a doc read doesn't report it (it shows the value as it is).
  **`blob_refs` is how a host finds them:**
  - `Session::blob_refs(conn)` (needs read) returns `BlobRefs { refs: Vec<BlobRef { blob, state
    }>, missing }`, `state` being `BlobRefState::Present` or `Missing`, and `missing` how many of
    those `refs` are `Missing`. **It depends on the history right,** since a blob's id says the
    bytes were once in the doc. With it: every name on record, including those only a version, a
    revert record or a deleted element holds. Without it: only what `ReadResult::content` shows
    (a list's live elements and a map's values), and `missing` counts those alone.
    `DocStore::blob_refs(id)` is the host's: every name on record, with no rights check.
  - `Session::blob_refs_at(conn, version)` (needs read and history;
    `DocStore::blob_refs_at(id, version, roots)`): the same for what that stored version names. A
    purged value names nothing.

  `state` says whether the blob's index row is there now, so it also shows a blob whose space key
  was destroyed. Reading the bytes of a missing blob is `BlobError::NotFound`, as ever.
- **A blob that arrives after its name** reads `Present`, and is **never collected here while the
  row names it**: the doc's next load, purge or change naming it takes the count, and so does
  `gc()`, or a purge's removal, that would otherwise take the blob, in the removing transaction.
  One read of the table per removal with something to remove. A row names a blob only in its
  doc's own space, since ids are keyed per space.
- **Load.** A session's load takes what's missing for the blobs the live doc names, in its own
  transaction, and writes nothing when there's nothing to take.

### Older kits (N−1)

The table is additive, with no format bump, created by the first name.

- **Reading and writing:** an older kit opens, reads and writes the store as before.
- **Its blob GC honours this kit's references,** because they're counted in `blobs.refs`, which
  every kit's GC reads. It doesn't read `doc_blob_refs`.
- **Store-file rewrite (and so purge):** refused before anything changes
  (`StoreError::NewerData`, `MPC-E502`), table named, as for `authored` and `client_kinds`.
  Routine history compaction is unaffected.
- **Doc delete:** not refused, and it can't erase a table it doesn't know, so the rows and their
  counts outlive the doc and its blobs stay. Every open here gives them back
  (`sweep_orphans`), keeping each blob's time: an open has no host clock, and nothing names the
  blob.
- **The limit.** An older kit takes no reference for a value it writes, and its GC doesn't read
  `doc_blob_refs`. **A name written on an older kit is unprotected until this kit's next load of
  that doc:** with no other reference, the older kit's GC collects the blob past its grace while
  the doc still names it, and **a blob already collected can't come back**. The same goes for a
  blob that arrives after its name while an older kit is running. After the upgrade such a name
  reads `Missing`, and a blob still there gets its hold at the load. One more case needs an older
  kit in the loop: a name it wrote in one doc has no row until that doc loads, so if another doc
  holds the blob and lets go first, `gc()` here can collect it. **The load's heal reads the live
  doc only:** a name an older kit wrote that only a version or a revert record now holds stays
  unprotected until a purge's recompute, and restoring that version after its blob was collected
  reports it `Missing`. With no older kit, every name has its row in the change's transaction, and
  none of this arises. A pack that needs more on an older
  kit uses `BlobStore::retain`. `tools/n1/n1.sh node-refs` pins both the case that holds and this
  limit.

## The carrier

A file type the kit models only in part (a `.pptx` deck: slides and shapes modelled, masters,
media, charts and the rest opaque) is written back by **splicing** the doc's changes into the
file's own bytes, so nothing the pack doesn't model ever enters the engine. The kit keeps those
bytes, the **carrier**, and hands them to the pack (`session/live/carrier.rs`,
`store/live_carrier.rs`).

- **Opting in.** `Pack::wants_carrier() -> bool` (default `false`) and
  `Pack::encode_from(&self, carrier: &[u8], content: &[(String, Neutral)], codec: &[u8]) ->
  Result<Vec<u8>, PackError>` (default: `encode`, ignoring the carrier). For a pack that opts
  in, every rendering of the live doc as a file goes through `encode_from` with the carrier:
  the write-back, the checks of whether the file holds the doc, `read`'s bytes, `file_now`,
  a conflict copy of the kit's version; and every rendering of a version, with that version's
  carrier (below): `file_at`, and the comparisons that remove conflict copies. Without a
  carrier held for the live doc (a doc never synced with its file, or one whose carrier
  couldn't be kept) the kit renders the live doc with `encode`. A pack that doesn't opt in sees
  no change: no hook call, nothing kept.
- **What it is:** exactly the bytes the kit last read from the file or wrote to it, at the sync
  point. It is taken at every read of the file that is the sync point (the open, an outside save
  taken in, any read of the file as last synced) and at every kit write; an echo of an older
  write, a declined save or a missing file changes nothing. An outside save taken in is the
  carrier (with its pairing) **before anything renders the doc that took it**: the settle
  that decides whether the doc is clean, a write-back, a read. Rendering it into the bytes from
  the sync point before would splice into the wrong file (and pair with keys a re-keying pack
  took out of the doc).
- **The pack's rules** (`Pack::encode_from`'s docs): it decodes the carrier itself and splices
  only what differs; untouched is byte for byte (content equal to what the carrier decodes to
  returns the carrier, so it is idempotent); the result decodes to the content; a pack that
  can't splice returns `PackError` and the file is left as it was.
- **Where it lives:** a blob in the doc's space (content-addressed, keyed per space), named by
  one row of the additive per-doc table `live_carriers` (`doc` → the blob's space number, id and
  size), which holds one count on the blob's `blobs.refs`, taken and given back in the
  transaction that changes the row. A blob a carrier leaves with no reference is **removed at
  once** (index and file), so no older carrier waits in the blob folder for GC. Without a blob
  store the carrier is kept in memory only and taken from the file again after a reload.
  Memory: the session holds the carrier's bytes while loaded (`Status::estimated_bytes`
  counts them).
- **Each version keeps its carrier**, the file's bytes as of that version: one row of the
  additive table `version_carriers` (`(doc, version)` → the blob and the version's seq), with
  one count on the blob (many rows share one blob). A version takes the live carrier in the
  transaction that stores it; when the carrier becomes the file's bytes at a sync point (a
  write-back, an outside save taken in, a read of the file as last synced), every version at
  that point's seq takes them, since the file then is exactly that version's file (an outside
  save's version takes the save; the version before it keeps the kit's write); the doc's first
  carrier also goes to the versions at its seq that have none (the import's). A version's
  carrier gives its count back when the version goes: retention, a purge that erased it, a doc
  delete; rows whose version an older kit dropped are swept at the next load.
- **A version's file** (`Session::file_at`) is that version spliced into its carrier, byte for
  byte, also after later edits and after an app's save that changed the opaque bytes. A version
  with no carrier (cut by an older kit, or before the doc had one, or one a purge erased) is
  refused, **`MPC-E208` `version_no_carrier`** (exit 4; its content is still readable with
  `show --version`), never `encode`'s file without its opaque bytes.
- **Conflict copies** of a live doc of such a pack are compared, on `tick` and by a purge, with
  what the kit wrote: the kept version spliced into its carrier. So an untouched copy is
  removed after its keep, and a purge removes one holding content it erased, as for any pack.
- **No put loses its blob to a removal at once** (`blob.rs`): a put is *waiting* until its
  writer has taken its reference (the kit's own writers settle it in the transaction's wake:
  the carrier, tier-0 writes, saves, merges and imports) or `BlobConfig::gc_grace_ms` has run
  out, and a removal at once (a replaced carrier's, a purge's) leaves a waiting blob (a purge
  reports it as shared). So another doc that put the same bytes never finds them gone when it
  references them.
- **Reload.** With the doc, the stored carrier is read and kept only if it still hashes to the
  sync point; otherwise (an older kit wrote the file since, a crash between a write and its
  carrier, a doc moved to another space) its row goes, its blob with it if nothing else holds
  it, and the file's next read at the sync point is the carrier. A doc opened without its
  file renders from the stored carrier.
- **Erasure.** A purge writes the doc back first, so the purged doc becomes the carrier and the
  one holding the erased content is removed at once. It drops the carriers of the versions it
  erased (taken whole, or with content redacted) and of any version whose carrier holds a
  purged text, and removes their blobs at once (`PurgeCounts::blobs_removed`; one still
  referenced, or a waiting put's, is `NotReached::SharedBlobs`). After a history purge, a
  version purge or a participant erasure a byte scan of the store file and the blob folder
  finds none of the erased content. When the file can't be written back, the live carrier
  stays as the file's last-written copy, reported as `NotReached::File` with the file and its
  sync replica. A doc delete gives every count back (blob GC removes the blobs past its
  grace).
- **Never leaves the kit** but to `encode_from` and the view index's derive hook (below): no
  read, export, wire or event carries it. What leaves is what `encode_from` returns (the file, a
  version's file) and what the hook derives from it (a keyed render hash, never a raw digest).
- **The view index reads it** (`Pack::view_derive`, `view_index::ViewCarrier`). On the live
  tier the derive hook gets the carrier with the keyed state (`ViewSource::Live(state,
  carrier)`; `None` for a pack that keeps none, or before the kit holds one), for what only the
  file's bytes hold: a deck's fonts, each slide's render hash, field kinds, a group's children,
  the boxes placeholders inherit from their layout.
  - **The live store wins.** A field the store models is never read from the carrier; an
    element the carrier holds and the store changed is derived from the store's value (a
    group's children are placed from the group's live box; a placeholder the store gave a box
    has that box, not its layout's). The carrier supplies only what the store doesn't model.
  - **Decoded once per carrier.** The pack decodes it through `ViewCarrier::decoded`, which
    runs the decode on the first read after the carrier changes and keeps the result with it
    (test builds count each run: `differential::take_carrier_decodes`). A change of the doc
    reuses it; only a new carrier (the kit's write, an outside save taken in, a reload, a
    purge's new doc key) is decoded again.
  - **Kept by (carrier id, rev).** `Session::view_index` keeps the index it built, by the
    carrier's id (the keyed hash of its bytes under the doc's key) and the doc's version, and a
    read gives it back until either changes: N reads of an unchanged doc build nothing and
    decode nothing. Dropped with the live view (a purge, a reload to another version).
  - **The keyed watch reads the same kept index:** a snapshot's view index, and each change
    frame's view of the change (`ViewChange`: the index before and after it, for
    `Pack::watch_extras`; the kit's `render_hashes` are the containers whose hash changed
    when the pack gives none). While a watch is open the index is built once per change, and
    the next read gets it kept.
  - A render hash the pack works out is keyed under the doc's key (`ViewCarrier::render_hash`)
    before it goes in the index. `encode_from` is unchanged, and the blob tier reads no file
    bytes for its view index (its source is the version's structure index).
- **Reads never render the file.** A structured read verb (a pack's `structured_read`) on a
  keyed doc reads the keyed state and the read's version only: no content copy, no `encode` or
  `encode_from`, no "does the file hold the doc" check. Only a caller that asks for the file's
  bytes renders it: `read` (its `bytes`), `file_now`, `file_at`, the kit's text read verbs
  (`cat` and the rest read the file's text), and a table's read verbs, which print and take
  line numbers (positions in the rendered file) and so fail as before when it can't be
  rendered. A reader is still told when the doc's file can't be rendered: the last rendering
  of the live doc (a write-back, a sync check, a flush) keeps its failure with the doc's
  version, and a structured read at that version gives its result with a warning naming that
  error, without encoding (**changed in the render net**: before, it returned the error in
  place of its result; [When the file can't be rendered](#when-the-file-cant-be-rendered)); once the
  doc changes, the next rendering decides again.
- **An open renders only what it doesn't know.** Opening the file compares it with
  the sync point by hash, never by rendering the doc, when the store knows what the doc renders
  as: a fact recorded where the kit learns it (a write-back, which rendered the doc and wrote
  it; an open that rendered it to compare; a carrier pack's import, by the carrier's contract
  that an untouched doc writes back byte for byte), as the doc's log position, the bytes'
  keyed hash and the codec settings (the sync table's third row). When the fact names the
  synced bytes at the doc's version, nothing renders; otherwise (an outside save, a crash
  before a write-back, a store from an older kit) the open renders to compare as before, and
  records what it learnt. So opening an untouched file renders nothing, the first open
  included.
- **One encode per sync point.** An edit renders nothing: it is durable in the store when it
  returns, and the doc is dirty until the next write-back, which renders it once and writes the
  file (the write-back when due on `tick`, after `Config::write_quiet_ms` without a change or
  at most `Config::write_max_delay_ms` after the first unwritten one; `flush`; an unload; a
  purge). So N verbs between two sync points cost one rendering, at the sync. A flush's hash is
  the file's when the doc is clean (no second rendering). The promise is unchanged: a change is
  never lost once its call returns (the store holds it; a crash before the write-back writes it
  at the next open), and the file catches up at the next write-back.

### Older kits (N−1)

The tables are additive, with no format bump, created by the first carrier. What the doc
renders as is a third row of the existing sync table, `(doc, 2)`: an older kit reads
rows 0 and 1 only, and moves, copies and deletes a doc's rows by range, so it carries the row or
drops it with the doc; its own syncs leave it naming an older position or hash, which this kit
then doesn't take for the sync point's, and renders to compare. This kit on an older store finds
no row, renders to compare once, and records it.

- **This kit on an older store:** no table, no carrier: the first read of the file at the sync
  point is the carrier, and the versions at that point take it. The versions the older kit cut
  elsewhere have none: their `file_at` is `MPC-E208`.
- **An older kit on this kit's store:** it reads and writes the store as before; its blob GC
  keeps every carrier (the count is in `blobs.refs`); its own writes leave the row naming bytes
  the file no longer holds, which this kit drops at the next load (above); it refuses a rewrite,
  and so a purge, before anything changes (`StoreError::NewerData`, `MPC-E502`, naming
  `live_carriers` or `version_carriers`), as for `doc_blob_refs` and `live_copies`; its
  retention leaves the rows of the versions it drops, which the next load here sweeps; its doc
  delete leaves the rows and their counts, which every open here gives back (the orphan
  sweep), keeping the blobs' time. A version it cuts has no carrier. Its own removals at once
  (a tier-0 purge) don't know waiting puts.
- `tools/n1/n1.sh layout-carrier` / `node-carrier` checks both ways against a previous release.

## The carrier's pairing

A pack whose units have no id in the file (rows, timeline items, scene objects) **mints** its
keys, so once a live insert or an app's save has moved the units, `decode(carrier)` can't give
the live keys back. The kit keeps the carrier's **pairing** with it: the carrier's keys, in the
order the pack's decode yields its units (`session/live/carrier.rs`,
`store/live_carrier.rs`; design: `docs/design/carrier-synced-content-r0.md`).

- **Opting in.** `Pack::wants_pairing() -> bool` (default `false`), `Pack::pairing(content,
  codec) -> Result<Pairing, PackError>` (default `list_pairing`: each list root's keys in list
  order) and `Pack::encode_from_paired(carrier, pairing, content, codec) -> Result<Vec<u8>,
  SpliceError>` (default: `encode_from`, ignoring the pairing). A pack that doesn't opt in sees
  no change: no pairing made or kept, `encode_from` called as before.
- **Made** once per sync point, from the content the file holds there: the content a kit write
  rendered; the save, once the replica holds an outside save taken in (with the save as the
  carrier, before anything renders the doc that took it); the doc when a change that moved no byte
  makes the replica the doc (same bytes, maybe new keys); at an open whose stored pairing
  doesn't name the stored carrier and sync seq, the stored synced state. Test builds count
  each (`differential::take_pairings_made`): N reads make none.
- **Kept** beside the carrier in memory and in one additive table, `carrier_pairings` (`(doc,
  slot)` → the carrier blob it pairs, the sync seq, the keys; the live slot is `u64::MAX`, a
  version's is its id), in the carrier's transactions: a new live carrier and every version at
  its seq take it; a version cut takes the live one (its carrier is the live one, from the last
  sync point, so a version cut between two syncs pairs exactly); a version's row goes with its
  carrier (retention, purge, sweep, doc delete). **Keys only**, never a value: a purge has
  nothing in it to erase, and the values a pack splices against come from the carrier alone.
- **Handed over** with every rendering: the live doc's (write-back, sync checks, `read`'s bytes,
  `file_now`, a conflict copy) with the live pairing; a version's file (`file_at`, the copies'
  comparisons) with the version's own. A version whose pairing is missing or names another blob
  is `MPC-E208`. **A version cut before the doc had a pairing** (by an older kit, by a build
  before the pairing existed, or while the pack didn't pair) has none, and stays `MPC-E208`: its content is
  readable with `show --version`, and the kit never pairs it by guess. This is accepted, not a
  gap to close later.
- **A pairing that doesn't fit** (`SpliceError::PairingMismatch`): nothing is spliced and the
  kit never falls back to another hook. The live doc's rendering is refused, **`MPC-E521`
  `pairing_mismatch`** (exit 1): the file is left as it was, the doc keeps its changes, and the
  next outside save sets carrier and pairing again. A version's file is `MPC-E208`.
- **Whether the doc holds an outside save** is, for a keyed doc that isn't a table, a keyed
  comparison: the doc after the save's edits against the synced state with the save's edits
  (on a throwaway copy of the replica). No pack call: rendering the doc into the save's bytes
  would pair it with keys the replica doesn't hold yet. Tables render and compare as before.

### Older kits (N−1)

One additive table, no format bump, in the doc tables (delete, rewrite) and the orphan sweep. An
older kit on this store keeps no pairing; its writes leave the live row naming another blob or
seq, which this kit makes again at the next open; it refuses a rewrite, and so a purge, naming
`carrier_pairings` (`MPC-E502`); its doc delete leaves rows the next open here removes. This kit
on an older store finds no rows: the open makes the live pairing from the stored synced state,
and the versions an older kit cut have none (`file_at` is `MPC-E208` for a pack that pairs).
- `tools/n1/n1.sh layout-pairing` / `node-pairing` checks both ways against a previous release:
  it ignores the pairing rows, refuses a rewrite naming `carrier_pairings`, and leaves a deleted
  doc's rows, which this kit's open sweeps.

### The view hooks read it

The view index's hooks (`Pack::view_derive`, `Pack::view_derive_change`,
`Pack::view_placement`) get the live carrier as `ViewSource::Live(state, Some(carrier))`, and
`ViewCarrier::pairing()` is the carrier's pairing, a read-only borrow (`None` for a pack that
doesn't pair, or while the kit holds none). A hook finds a unit's file-only facts by its key
through it (the key's place in `Pairing::keys(root)` is the unit's place in the carrier's
decode), not by the unit's live position: units that come, go or move between carriers don't
shift the others' facts, and a unit added since the carrier has none. So such a pack can keep
the index through every change (`view_derive_change` answering `true`) instead of having it
built whole for the rest of the session. A new pairing on the same carrier (a sync point that
moved no byte) builds the index whole once; the pack's decode of the carrier is kept. No wire
or store change.

## A file the pack can't write

A pack whose write-back can refuse a content (a splice that can't express a change: a driven
value, a list insert, a field it doesn't write) must never leave the doc holding what its file
can't. Two pieces: the pack refuses such a change up front, and the session stays readable if a
doc can't be rendered anyway.

### A pack's check of every live change

- **The hook.** `Pack::checks_edits() -> bool` (default `false`) opts in;
  `Pack::check_edit(view, edits) -> Result<(), PackRefusal>` (default: every change passes)
  judges a change. `view` is the doc before the change, `edits` the change as the session
  applies it (normalized). Pure and bounded (O(edits)), no I/O, and in agreement with the
  write-back (the pack's write-back and its check share their rules). A pack that doesn't opt
  in is never asked and no view is built for it.
- **Every writer is asked**, people included, at the one place every live change passes
  (`Session::commit`): an edit (`edit_ops`, `edit_ops_with`, `edit`, `replace_text`), a pack
  verb's change, a host's, `write --base`, the hunk channel (`edit_at_base`), undo, redo,
  revert, restore, a table's undo. A change of several steps (an undo of several batches) is
  asked step by step, each on the doc after the steps before it; a later step's refusal
  reloads the doc from the store, as any later step's failure does.
- **Not asked:** an outside save and the import (they are the file), and a purge's removal
  (erasure always goes through; the net below covers a purge that leaves the doc unrenderable).
- **A refusal** is `SessionError::PackRefused(PackRefusal { code, message })`: **`MPC-E823`
  `pack_refused`** (exit 2), the pack's own code in `details.code` and why in
  `details.reason`. It comes back at the call; nothing applies, the version doesn't move, no
  change event, no undo entry.
- Rows: `tests/pack_check_edit.rs` (a person's edit, an agent's verb and computed edit, an
  undo, an accepted change, a pack that doesn't opt in, a text doc, a purge); plant
  `KeyedMutant::EditCheckDropped`, caught by the person's row alone.

### When the file can't be rendered

If the pack can't render the doc as its file at its version anyway (a pack that doesn't check
its changes, a purge's removal, a pairing that doesn't fit, `MPC-E521`), the doc stays
readable:

- **A whole read** (`Session::read`) gives the doc's `content` and `text_by_root` at its
  version, with `bytes` **the file as last synced** (the carrier the session keeps; empty for
  a pack that keeps none) and `ReadResult::render_failed` the pack's error. Nothing moves: no
  pairing is made, no rendering recorded, no carrier taken; the doc stays dirty, and the next
  rendering that works writes the doc, not the synced bytes.
- **A pack's structured read verb** on a keyed doc gives its result, with a warning (one
  `note:` line in `ToolOutput::warnings` naming the error's id) when the last rendering at the
  doc's version failed. It never renders.
- **Still failing, as before** (they print or take positions in the rendered file, which the
  synced bytes would get wrong): the kit's text read verbs (`cat` and the rest), a table's read
  verbs and line addresses (`MPC-E176`, `MPC-E177`), `file_now`, `file_at`, an export, a flush.
- **The tick** reports a write-back that can't render the doc **once per version**: the first
  tick's error goes in `TickReport::errors`; later ticks at that version skip the write-back
  while the failure stands. A new version (a change, an undo), or a new carrier (an outside
  save), tries again. A disk error is retried every tick, as before.
- **No base from the synced bytes.** A whole read given the synced bytes isn't that version's
  file, so its version is no base for a whole-file write: `write --base` (text), a table's
  `write --base` and `write --base live` with `--seen` at such a version are
  **`MPC-E824` `base_unrendered`** (exit 2), nothing applied. The session keeps those versions
  in memory as ranges, at most 32; past that the two oldest ranges merge into one, which
  refuses the versions between them too (it only refuses more: the writer reads again, and
  writes once the file renders). A reload forgets them, as it forgets read bases.
- Rows: `tests/render_net.rs` (the whole read, the structured read and its plant
  `KeyedMutant::ReadReplaysRenderFailure`, three ticks giving one report, the base guard on a
  table and a text doc, no pairing and the doc dirty); the changed rows in
  `tests/live_carrier.rs` and `tests/live_paired.rs`.

## Store: the host's table

`DocStore` has a small key-value table for the host's own records next to the docs (same
transactions, hand-off and backups): `host_put(ns, key, value)`, `host_get`, `host_delete`,
`host_scan(ns, prefix) -> Vec<(key, value)>` (key order, one consistent read), and
`host_batch(&[HostOp])` for several writes in one transaction. Each call is one durable
transaction. Namespaces and keys are opaque strings: **the kit never reads, interprets or
erases these rows**, so erasing them (a person's data, a deleted workspace) is the host's job.

## Changelog

### Amendment 18 (unreleased, additive): stable error ids

- Every refusal has a stable id, `MPC-Ennn`, in one registry (`k2_mpc_base::errors`,
  `docs/ERRORS.md`): never reused, never removed, never changing an exit code. `report()` on
  every error type, `refusal()` on `WriteOutcome` and `UndoOutcome`, and
  `ToolOutput::refusal` for an edit verb's in-band "no" give an `ErrorReport` (plain text
  with the id appended, or the `--json` object). `explain` and `capabilities`
  (`errors::run_meta`) are generated from the registries. Hosts: `docs/HOST-ERRORS.md`.
- `ToolOutput::stderr_summary` of an in-band refusal ends with ` (MPC-Ennn)`.

### Amendment 17 (v0.9.3, additive): edits on the doc itself, the runtime check, outside edits at element identity

- **Edits on the doc itself:** every edit a session makes (verbs, `write --base`, undo, redo,
  revert, restore, outside edits, import, promotion) is made on the doc as the participant's
  client (`transact_mut_as`), not on a throwaway replica of the whole doc. Results are
  byte-identical; the cost no longer follows the doc's history the way the replica's did
  (`docs/evidence/v0.9.3-edit-path.md`). Nothing changes for hosts.
- **The runtime check:** `Config::edit_check_every` (default 1,000; [Limits](#limits-config)),
  `AuditEvent::EditPathMismatch { key, client, change }` and `TextCacheMismatch { key, root,
  change }` (additive: `AuditEvent` is `#[non_exhaustive]`).
- **Outside edits** are reported to undo regions and subscribers at element identity (from
  each element's ID before and after the merge), not as a diff of the live text: in repeated
  text the diff named other elements, and an undo could conflict on text nobody had touched.

### Amendment 16 (v0.9.2)

- **Claims at a shared edge** ([Agent presence](#agent-presence-amendment-13)): two
  participants' claims never overlap. Text typed where they meet joins the typist's own
  claim if they hold one there, otherwise the one acquired first; the other claim carries
  it outside and isn't touched by it (`Edited`, `Respect`). Was: both took it, and the two
  claims overlapped (the v0.9.1 soak's finding).
- **`approvals --all`** (and `log --pending --all`): settled approval records too, newest
  first; the pending-approvals row gains a case for each name, both tiers. `LogQuery::settled` /
  `LogQuery::with_settled()` (additive: `LogQuery` is `#[non_exhaustive]`).
- **Tier 0 → text promotion keeping history** ([Tier 0 → text](#tier-0--text-v092)):
  `SessionManager::promote_blob_file` / `promote_blob` turn a blob doc that now reads as text
  into a text doc with the same key and doc id, in one store transaction (no format change).
  Versions that decode become text versions (one change each, by the original author at the
  original time, approvals carried); the rest stay as the doc's tier-0 history
  (`Session::tier0_log`, `read_tier0_version`, `set_tier0_approval`, `purge_tier0`). New:
  `Promotion`, `Promoted`, `AuditEvent::Promoted`, `NotReached::Tier0History`.

### Amendment 15 (v0.9.1, additive): one guarded edit call, a `run_tool` flag, `approvals`, one BOM

- **`Session::edit_with_options(conn, root, &EditOptions, f)`**: `edit_with` with the claim
  policy and `if_version`, both under the lock ([Editing](#editing)).
- **`VerbSpec::runs_through_run_tool()`** (data: `parity::RUN_TOOL_VERBS`, plus pack verbs)
  and **`VerbSpec::alias_of()`** (`parity::ALIASES`).
- **`approvals [--on-behalf-of me|P]`**: a host-neutral alias of `log --pending` (the
  pending-approvals row), both tiers. Pack lists may leave it out.
- **`Pack::writes_bom(root, codec)`** (provided) and `codec::text_file::BOM`: a `write` body
  read with `cat` no longer doubles the BOM ([Writing a BOM file](#writing-a-bom-file)).
- **Fixed:** blame keeps `restored_by` on a partly restored line ([Blame](#blame): ties);
  last-edit ranges no longer expand over others' text or point past the end
  ([Last edits](#agent-presence-amendment-13)).

### Amendment 14 (v0.8.0): `--if-version` on edit verbs; claim ends carry lines and version

**Additive (tools):** [`--if-version V`](#--if-version-on-edit-verbs-amendment-14) on every
edit verb through `run_tool` (kit and pack verbs): checked under the session lock with
`edit`'s `if_version` check, before every other refusal but admission; stale is
`SessionError::Stale` (exit 1), nothing applied. Read verbs refuse it (exit 2).
`tools::Tool::if_version()`. No new error variant, exit code, or store change (format 4).

**Behaviour:** `SessionError::Stale` displays as `doc changed since {expected} (now
{actual})` (was `doc moved: expected version {expected}, it is at {actual}`), for `edit`'s
`if_version` and tier 0's stale base too. `sed --i` (an abbreviation of `--in-place`) is now
ambiguous with `--if-version` (exit 2); `sed -i` and `--in-place` are unchanged. The parity
registry's edit verb usages name `[--if-version V]`.

**Breaking (events):** `AuditEvent::ClaimEnded` and `AuditEvent::ReservationEnded` gain
`lines: LineRange` and `version: Seq`, the range's current lines and the doc's version as
it ends ([Claims](#claims)). The variants aren't `#[non_exhaustive]`, so a host that
destructures them without `..`, or builds them, must add the fields.

### Amendment 13 (v0.7.0): agent presence (claims, the claim policy, notes, activity)

**Additive (Rust API):** [Agent presence](#agent-presence-amendment-13). `Session::claim`,
`renew_claim`, `release_claim`, `claims`, `claim_remaining_ms`, `register_waiter`,
`cancel_waiter`, `reservations`, `activity`; `edit_with_policy`, `replace_text_with`, `write_base_with`
(`WriteReport`), `run_tool_with` (`tools::ToolOptions`); types `ClaimId`, `ClaimInfo`,
`ClaimPolicy`, `ClaimEnd`, `Waiting`, `ReservationInfo`, `ReservationEnd`, `ForEdit`, `Note`, `NoteKind`, `Notes`,
`ActivityEntry`, `ActivityKind`. Fields on `#[non_exhaustive]` types: `RosterEntry::claims`,
`last_edit`; `ToolOutput::notes`, `for_edit`; `ReadOutput::touched`; `Config` (twelve, see
Limits). Enum variants (all `#[non_exhaustive]`): `SessionError::Claimed` (5), `NoClaim`
(4), `ClaimContended` (2), `BadClaim` (2); `AuditEvent::ClaimTaken`, `ClaimEnded`,
`Reserved`, `ReservationEnded`;
`Action::Claim`, `Activity`; `parity::Api::Claim`, `RenewClaim`, `ReleaseClaim`, `Activity`;
`parity::VerbValue::Claim` (boxed), `ClaimsReleased`, `Activity`. **No new exit code:** `Claimed` is
5, `LEASED`'s meaning (someone else holds it for now). Read verbs take `--for-edit [--ttl
MS]`. Memory only; **no store change** (format 4).

**Behaviour:** none for existing calls (the old edit calls are `ClaimPolicy::Ignore`), except
that a connection holding, waiting for, or reserved a claim's range doesn't idle out until
that ends. **Claims coordinate agents only:** `Respect` and reservations refuse
`ParticipantKind::Agent` and nothing else.

**Breaking (text parity lists, harness struct):** the registry gains `claim`, `claim
--renew`, `claim --release` (serving the caret row) and `activity` (the who's-here row). A
text pack's caret row must list the claim verbs (`ParityRow::live(P::Caret, &["cursor",
"claim", "claim --renew", "claim --release"])`; the old `intent` placeholder goes) and its
who's-here row `activity`, or `check`
reports `VerbNotListed`. `parity::PresenceObs` gains `claims: Vec<ClaimObs>` (a pub struct
without `#[non_exhaustive]`: a pack that builds one by hand must add it). `PersonAction`
is unchanged.

### Amendment 12 (v0.6.0): exact-text replace (`replace --old/--new [--all]`)

**Additive (tools):** a third mode of `replace`, exclusive with `--lines`/`--range`
([Tools](#tools)). Exit 0 applied (or a no-op when `--old` equals `--new`), 1 no match or
more than one (nothing applied, report on `stdout`), 2 usage. No new type or error variant;
`ToolOutput.stdout` / `EditOutput.stdout` now also carry its report. No store change.

**Breaking (text parity lists only):** `replace` serves the find-and-replace row besides
the typing-over and format rows, with exits `0, 1`, and the find-and-replace row has three
`replace` cases in `kit_cases`. A text pack's find-and-replace row must list `replace`
(`ParityRow::live(P::FindReplace, &["sed -i", "replace"])`), or
`check` reports `VerbNotListed`. `PersonAction` is unchanged; tier 0 is unaffected.

### Amendment 11 (v0.5.0): approvals for on-behalf blob writes; store format 4

**Additive (Rust API):** `BlobSession::set_approval`, `approval`, `approvals`;
`BlobApproval { version, approval, restore_to, later }`; fields on `#[non_exhaustive]` types:
`BlobLogEntry::approval`, `BlobBlame::approval`, `PurgeCounts::approvals`,
`parity::BlobObservation::approvals`; `parity::VerbValue::BlobApproval`;
`BlobStage::assistant`; `DocStore::blob_approval`, `blob_approvals`, `set_blob_approval`.
No new error variant: `NoApproval { seq }`, `StoreError::NoApproval(doc, seq)` and
`AuditEvent::Approval { seq }` carry the version for a blob doc (as `ExternalEdit` does).

**Breaking (tier-0 parity lists only):** `approve`, `decline` and `log --pending` serve both tiers
(`VerbSpec::tiers`) and the approve and pending-approvals rows have tier-0 cases (`kit_blob_cases`),
so a tier-0 list that defers them now fails (`StaleDeferral`, and the verbs are in
`Registry::for_tier(Tier::Blob)`): make them live. A text pack's list is unchanged.

**Store format 4** (reads 3; **no downgrade**): a new table `blob_approvals` keyed
`(doc, version)`, the same record as `approvals`. Why a table and not a tagged key in
`approvals`: every reader of `approvals` (text purge, the revert window, the pending cap,
`approvals(conn)`) keys it by text change position; a separate table means none of them can
take a blob version for a change, with no key-format change to the existing table. A
format-3 store is upgraded **in place** on open, in the open's transaction: the table is
created and every on-behalf blob version it holds gets its `Pending` approval (nobody could
settle them before), then it is stamped 4. A format-3 build (v0.4.x and older) refuses a
format-4 store with `StoreError::Newer { found: 4 }` instead of writing on-behalf blob
versions without approvals, leaving `blob_approvals` rows behind on a delete, or failing in
`rewrite_file` mid-purge. Keep the v0.4 build's backups if you might roll back.

**Behaviour:** an on-behalf blob write or restore records a pending approval (it still
applies at once); a purge counts the purged versions' approval records (kept, metadata only);
`delete_doc` / `delete_space` and `rewrite_file` cover the new table.

**Not built (proposed):** a pending cap for blob docs like text's `approvals_backlog` (text
caps pending **revert records**, which hold content; a blob version is kept anyway, nothing
is lost by a long pending list). Say if you want one.

**Hosts:** route `<host> doc approve|decline <version>` on a blob doc to
`BlobSession::set_approval` and print `restore_to` / `later` on a decline ("restore version N
to undo it; versions M… came after it and would be replaced too"); `log --pending
--on-behalf-of me` from `BlobSession::log` (`approval == Some(Pending)`), or the tab's list
from `approvals`; show `approval` in the blob log and blame; make the approve and pending-approvals
rows of your tier-0 list live and run `parity::check_blob`.

### Amendment 10 (v0.4.0): tier flags, lease verbs, the blob log, conflict copies

**Breaking (Rust API):**
1. `VerbSpec` gains `tiers: &'static [Tier]` (a struct literal needs it).
2. `PersonAction` gains `Lease`, `ReleaseLease` and `BreakLease`: every
   pack's exhaustive `match` must map them (a text pack: N/A), and a pack's list should keep
   to its tier (`PersonAction::for_tier(Tier::Text)`).
3. `Registry::kit()` is the **text** tier's verbs (`KIT_VERBS` now holds tier 0's too);
   `Registry::for_pack` refuses a pack verb named like any kit verb (`lease`...).
4. `parity::check` / `check_list` refuse a registry of another tier.

**Additive:** `parity::Tier`, `VerbSpec::applies_to`, `PersonAction::tiers`, `in_tier`,
`for_tier`, `Registry::for_tier`, `tier`; `Api::AcquireLease`, `RenewLease`, `ReleaseLease`,
`BreakLease`; the lease verbs in `KIT_VERBS`; the tier-0 harness (`check_blob`,
`check_blob_list`, `run_blob_case`, `kit_blob_cases`, `BlobCase`, `BlobStage`, `BlobPerson`,
`BlobAgent`, `BlobObservation`, `BlobVersionObs`, `BlobPresenceObs`, `BLOB_PATH`,
`BLOB_DOC`, `BLOB_MAX_BYTES`); `VerbValue::Bytes`, `BlobWrite`, `BlobStatus`, `BlobLog`,
`BlobBlame`, `Lease`, `Released`. `Host::conflict_dir` (defaulted); `BlobSession::log`,
`BlobLogEntry`, `BlobLogKind`; `BlobStatus::conflict_copies`, `ConflictCopy`;
`Config::conflict_copy_keep_ms`; `TickReport::conflict_copies_removed`.

**Behaviour:**
1. The conflict copy's name is `<name> (conflict <who> YYYY-MM-DD HHMMSS).<ext>` (was
   `(conflict YYYY-MM-DD HHMMSS from <who>)`).
2. With `Host::conflict_dir`, copies go to the host's folder, recorded relative to the
   file's folder (`BlobVersion::conflict_copy`, `AuditEvent::BlobConflict::copy` may now hold
   `../...`); without it, nothing changes.
3. `tick` deletes conflict copies after 30 days (see above).

**Store:** no change (format stays 3). A v0.3.x build reads a v0.4.0 record by joining it
to the file's folder, which resolves through the host's folder too. No new dependency.

**Hosts:** return your conflict folder from `Host::conflict_dir`; show
`BlobStatus::conflict_copies`; route `<host> doc lease [--ttl] | --renew | --release | --break`
to the lease calls (`lease --break` needs `Rights::owner`) and `<host> doc log` on a blob doc to
`BlobSession::log`; check your tier-0 command table against `Registry::for_tier(Tier::Blob)`
and run `parity::check_blob`.

### Amendment 9 (v0.3.1, patch): missing things exit 4

**Behaviour (exit codes only):** `tools::session_exit` maps every error that means "the thing
you named doesn't exist" to **4**, wherever it comes from:
`Store(NoVersion | NoDoc | NoApproval | NoBlob | NoBlobSpace)` (were 6),
`NoApproval { seq }` (was 2), `Blob(NotFound)` (was 1). A store error inside the blob store,
`Blob(Store(e))`, now exits as `Store(e)` does (4 for a missing thing, 6 for a real store
failure; was 1). Real store failures (`Db`, `Corrupt`, `Newer`, `Locked`...) stay 6.
No API or store change.

**Hosts:** nothing to change if you print `session_exit`; a host matching exit 6 to say
"store unavailable" no longer says it for a version that doesn't exist.

### Amendment 8 (additive): blame

**Additive:** `Session::blame`, `Blame` (`render`, `porcelain`), `BlameLine`, `UNKNOWN_PID`;
`BlobSession::blame`, `BlobBlame`, `BlobAuthor`. Variants on `#[non_exhaustive]` enums:
`Action::Blame`, `parity::Api::Blame`; `parity::VerbValue::Blame`. The `blame` verb in
`KIT_VERBS` (history kind, needs read and history, serves the blame row) with kit parity cases.

**Store:** one new table, `change_clocks` (client, first clock → end clock, change), written
in each change's transaction, erased with the doc, copied by `rewrite_file`. **No format
bump** (store format stays 3): a v0.2.0 build reads and writes a v0.3.0 store
(its changes get no clock rows, so blame shows their text by client owner without a change
id); only its `rewrite_file` refuses the table it doesn't know (an error, nothing dropped).
Changes made before v0.3.0 have no clock rows either. No new dependency.

**Behaviour:** none changes for existing calls.

**Hosts:** route the `blame [-L a,b]` verb to `Session::blame` (history right) and print
`Blame::render` with your name lookup (or `porcelain` for scripts), fenced for agents as
`show`'s text is (it holds doc text); the tab's blame gutter
calls the same method for the lines in view; tier-0 files call `BlobSession::blame`.

### Amendment 7: erasure (purge, participant erasure, keyed hashes; store format 3)

**Additive:** `Session::purge`, `PurgeRequest`, `PurgeScope`, `PurgeOutcome`, `NotReached`;
`BlobSession::purge`, `BlobSession::conflict_copies`; `DocStore::rewrite_file`,
`RewriteReport`, `DocStore::scan_for`, `DocStore::path`, `store::scan_file`, `scan_bytes`,
`Finding`, `MIN_MATCH`, `PurgeCounts`, `Redaction`; `Config::own_write_ttl_ms`. Fields and
variants on `#[non_exhaustive]` types: `VersionInfo::redacted`, `BlobVersion::redacted`,
`Action::Purge`, `AuditEvent::Purged` (with `PurgedScope`), `StoreError::NoRandom`,
`PurgedVersion`.

**Store format 3** (reads 2; a format-2 build refuses it with `Newer`): `doc_keys` (a random
per-doc hash key, erased with the doc); log entries v3, versions v2, blob versions v2 (all
can hold redactions); sync hashes keyed. A format-2 doc's plain SHA-256 sync hash is read
once, when its file is next read, and replaced by a keyed one. No new dependency.
**Until then a format-2 store keeps a plain SHA-256 sync hash for each doc not reopened
with its file (or purged) since the upgrade.**

**Behaviour:**
1. Sync and own-write hashes are HMAC-SHA256 under the doc's key, never a plain content hash.
   `FlushOutcome::hash` for a text doc is that keyed hash (still 64 hex
   characters), no longer the plain SHA-256: compare it only with the same doc's hashes.
2. Own-write hashes expire after `own_write_ttl_ms` (60 s): an editor saving a write of ours
   older than that is an outside edit (it was an echo, up to 8 writes back, before).
3. A version a purge redacted is never a `write --base` (`BaseExpired`).
4. `DocStore` transactions hold a read guard on the database (for the file swap of
   `rewrite_file`); no API change.
5. `session_exit`: `Store(CurrentVersion)` is 2, `Store(PurgedVersion)` is 4.
6. A `PurgeScope::Text` shorter than 8 bytes is refused (`BadEdit`, exit 2).

**Hosts:** map the `purge` verb (`--range`, `--version`, `--text` from stdin, `--and-remove`)
to `Session::purge` and print `not_reached` with "rotate the secret"; give `Rights::owner` to
the workspace owner and admins (Q21); choose pseudonyms for participant erasure; audit
`Purged`.

### Amendment 6 (additive): the parity framework and packs' own verbs (C-P)

**Additive:** `Pack::verbs()` (default `&[]`); `tools::PackVerb` (`PackVerb::edit`, `name`,
`usage`, `serves`, `exits`, `parse`), `tools::PackEdit`, `tools::is_kit_verb`,
`EditOutput::new`; `ToolError::unsupported`, `refused`, `usage` are now public. The
`parity` module: `PersonAction`; `Registry`, `RegistryError`, `VerbSpec`, `VerbKind`, `Api`,
`Source`, `KIT_VERBS`, `verb_form`; `ParityRow`, `RowStatus`; the harness `check`,
`check_list`, `run_case`, `render`, `kit_cases`, `Case`, `Stage`, `Person`, `Agent`,
`VerbOut`, `VerbValue`, `Step`, `Output`, `Observation` and its parts, `Failure`, `Side`,
`Report`, `edit_summary`, `undo_summary`, `rename_target`, `ACTOR`, `OBSERVER`, `DOC`,
`DOC_PATH`. No store change (format stays 2), no new dependency.

**Behaviour:** `run_tool` with a verb no kit tool has asks the pack before refusing it
(`Unsupported`, exit 2, as before when the pack has no such verb). A kit verb's name
always runs the kit's verb.

**Hosts:** route `<host> doc <verb>` for a pack's verbs to `run_tool` as for any tool; check
the host's command table against `Registry::for_pack` with `verb_form`; run the same
rows through the CLI against a headless daemon.

### Amendment 5 (additive): manager listing, delete, revert

**Additive:** `SessionManager::loaded_keys`, `recheck_rights`, `delete_doc`, `delete_space`;
`DocStore::delete_doc(id, now_ms)`, `delete_space(space, now_ms)`. Variants (on
`#[non_exhaustive]` enums): `Need::AuthorOrOwner`; `AuditEvent::RecheckFailed`, `DocDeleted`;
`SessionError::Deleted` (exit 4). No store format change (format stays 2).

**Behaviour:**
1. A refused `revert` is `Forbidden { need: AuthorOrOwner }` (was `Need::Owner`), in the
   error and in `AuditEvent::Refused`. A host matching `Owner` for revert refusals switches
   to `AuthorOrOwner`; `Owner` now only means breaking a lease.
2. `revert` is never more lenient than undo: in one edge case (two regions of one change came
   to touch, someone inserted at the shared edge, a deletion then crossed it) the right region
   now conflicts as `Taint`, as undo reports it, instead of merging (and, with `partial`,
   applying). Persisted carried bounds of pending records (one taint flag per region) now
   taint both edges when the index is rebuilt (conservative).

### Amendment 4: history

**Breaking:**
1. `UndoOutcome` is `#[non_exhaustive]`; `Applied` gains `skipped` and `blocked`, `Conflicts`
   carries `Vec<ConflictRegion>` (one per region, live coordinates, a `kind`) instead of
   merge3's `Vec<Conflict>`; new variants `Blocked`, `Dropped`, `HistoryLost`,
   `ClearedByPurge`.
2. `Config::undo_max_bytes` is now **per pid per doc** (both stacks), default **4 MiB** (was
   32 MiB per session), per spec U6.
3. `tools::session_exit` follows the exit table: `Store` exits **6** (was 1), `Leased` **5**
   (was 1), `Blob(TooLarge)` and `NoBlobStore` 4.
4. Behaviour: whole-text `merge3` (and `write_base`) on an **empty** base no longer lands two
   different writes (O5 needs a non-empty doc): it conflicts.
5. Behaviour: undo regions are per canonical hunk (a two-place edit can now partly conflict);
   hunks given to `edit` are coalesced when touching before they apply.

**Additive:** `Session::undo_with`, `redo_with`, `revert`, `restore`, `name_version`,
`versions`, `log`, `diff_version`, `show`, `clear_undo_history`; `UndoRequest`, `UndoMode`,
`ConflictRegion`, `ConflictKind`, `LogQuery`, `LogItem`, `DiffOutput`, `WriteOutcome::exit`,
`UndoOutcome::exit`; `store::ChangeInfo`, `ChangeKind`, `VersionInfo`, `DocStore::change`,
`scan_changes`, `version_infos`; `SessionError::Held`, `RevertTooOld`, `NoSuchChange`;
`Action::Revert`, `History`; `TickReport::versions_cut`, `versions_thinned`,
`reverts_dropped`; `tools::exit::{HELD, LEASED, STORE, LINK_LOST, TOO_OLD}`; `Config` fields
in the Limits table. Store: five new tables (format stays 2). Versions are now cut
automatically (idle, before large agent edits, before restores).

### Rename (2026-10-27)

The repo and crate are now `k2-mpc-base` (lib `k2_mpc_base`); the Markdown pack is
`k2-mpc-markdown` (lib `k2_mpc_markdown`). Paths: `../k2-mpc-base/crates/base`.
**Breaking:** `StoreError` is `#[non_exhaustive]` (add a wildcard arm if you match it).

### Amendment 3 (additive): tier 0

Nothing existing changes behaviour. New: the `blob` module (`BlobStore`, `BlobId`,
`BlobConfig`, `BlobError`, `BlobReader`, `BlobInfo`, `GcReport`, `PurgeReport`, `BlobStats`,
`Clock`); `session::BlobSession`, `BlobPack`, `AnyFile`, `BlobMerge`, `BlobRead`,
`BlobStatus`, `BlobWriteResult`, `LeaseInfo`, `LeaseEnd`, `conflict_copy_name`, `MERGE_PID`,
`REGION_MAX_BYTES`; `SessionManager::with_blob_store`, `blob_store`, `open_blob`,
`open_blob_file`, `get_blob`; `store::BlobVersion`, `BlobReason`, `BLOB_DOC_PACK`;
`DocStore::blob_versions`, `blob_version`, `blob_current`, `name_blob_version`,
`delete_blob_version`. Fields: `Rights::owner` (+ `with_owner`; never implied, not in
`full()`), `RosterEntry::region`, `holds_lease`, `PoolStats::blob_sessions`, `blob_count`,
`blob_bytes`, `blob_unreferenced_bytes`, `TickReport::leases_expired`, `conflicts`,
`Config::lease_default_ms`, `lease_max_ms`, `lease_auto_ms`, `blob_merge_max_bytes`.
Variants (on `#[non_exhaustive]` enums): `Need::Owner`; `Action::Lease`, `BreakLease`,
`Restore`, `Versions`; `AuditEvent::LeaseAcquired`, `LeaseEnded`, `LeaseBroken`,
`BlobConflict`, `BlobMerged`; `DiskCheck::Conflict`, `Merged`; `SessionError::Leased`,
`NoLease`, `Blob`, `NoBlobStore`. `StoreError::NoBlobSpace`, `NoBlob`, `CurrentVersion` are
added the way amendment 1 added `NoApproval` (that enum isn't `#[non_exhaustive]`; a host
matching it exhaustively needs a new arm). Store: four new tables, created on open; the format
stays 2 (nothing existing is re-encoded, and an older build reads a blob doc as another
pack's, `PackMismatch`). Internally, presence moved to `session/presence.rs`, shared by text
and blob sessions.

### Amendment 2 (additive): tools

`Session::run_tool`; the `tools` module: `Tool` (`parse`, `kind`, `verb`, `is_dry_run`,
`read`, `edit`), `ToolDoc`, `ReadOutput`, `EditOutput`, `Kind`, `VERBS`, `ToolOutput`,
`ToolError`, `ToolRunError`, `Fence`, `random_nonce`, `unified`, `exit`, `session_exit`,
`MAX_OUTPUT_BYTES`. Dependency: `regex-automata` 0.4 (MIT OR Apache-2.0). Nothing existing
changed behaviour; `read` now shares its code with the tools' read path.

### Engine hardening (after disk sync)

- **Breaking (Rust API, not the session contract):** `Doc::encode_state()` returns
  `Result<Vec<u8>, DocError>`. A doc holding pending updates can't be encoded reliably;
  every engine encode now runs under `catch_unwind`, and a
  doc an apply left pending (or that failed or panicked mid-apply) is **poisoned**: it refuses
  `encode_state`, `encode_diff`, `edit_as` and further applies with `DocError::Pending`
  until reloaded. A decode error poisons nothing.
- `check_client_update` (`untrusted-wire`) accepts blocks from other clients that the doc
  already has, as real Yjs resyncs carry held pending updates; anything past the doc's state
  from another client is still `ForeignClient` (rule in `ARCHITECTURE.md`, rule 4).
  `inserts_from` lists only genuinely new content.
- Sessions treat `Pending`, `Panic` and `Apply` from the engine as poisoning: the call fails,
  the session reloads from the store (`AuditEvent::Recovered`), and compaction or write-back
  never encodes from such a doc (`CompactFailed` then reload).

### Disk sync (additive)

`SessionManager::open_file`, `tick`, `poll_disk`, `TickReport`; `Session::file_changed`,
`check_disk`, `file_moved`, `flush`, `file_path`; `Status::disk`; `DiskState`,
`DiskCheck`, `FlushOutcome`, `is_write_temp`; `Config::write_quiet_ms`,
`write_max_delay_ms`, `disk_poll_ms`, `disk_read_max_bytes`; `Action::Flush`;
`AuditEvent::ExternalEdit`, `FileMissing`, `FileDeclined`, `FileRestored`, `DiskError`;
`SessionError::BadPath`, `Disk`; `DocStore::client_owned_by`, `last_version`;
`text::lines::align_insertions`. Imports now also record the disk-sync state. Behaviour:
`edit_with` and `replace_text` line-align pure line insertions (same text, different hunks).

### Amendment 1 (after `e307e43`)

Breaking changes, and only these:

1. **`Rights`** gains `history` and is `#[non_exhaustive]`: build it with `Rights::none()`,
   `read_only()`, `editor()`, `full()`, `.with_history(bool)` instead of a struct literal.
   `Rights::NONE` / `READ` / `EDIT` remain as aliases of the first three (no history).
2. **`Participant`** gains `on_behalf_of: Option<String>` and is `#[non_exhaustive]`: build it
   with `Participant::new(pid, name, colour, kind, via)` and `.home(..)` / `.on_behalf_of(..)`.
3. **`LogEntry`** gains `on_behalf_of: Option<String>`. Log records are now version 2;
   version-1 records still decode (as `None`). The store format is 2: a format-1 store is
   stamped 2 on open with nothing rewritten, and a build that reads only format 1 refuses a
   format-2 store (`StoreError::Newer`).
4. **`Need`** gains `History` and `Approver`, and **`Action`** gains `Approve` and
   `ReadApproval`; both enums are now `#[non_exhaustive]` (add a `_` arm), so later variants
   don't break hosts again.

Additive: `ChangeEvent::on_behalf_of`; `Session::set_approval`, `approval`, `approvals`;
`Approval`, `ApprovalState` (in `store`, re-exported from `session`);
`AuditEvent::Approval`; `SessionError::NoApproval`, `BadApproval`;
`StoreError::NoApproval`; `DocStore::approval`, `approvals`, `set_approval`; the host table
(`host_put`, `host_get`, `host_delete`, `host_scan`, `host_batch`, `HostOp`);
`EXTERNAL_PID` (`kit:external`, used by disk sync).
