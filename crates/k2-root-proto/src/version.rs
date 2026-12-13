//! Protocol numbers, the build marker, and semver.
//!
//! Protocol history (`prd-k2-root-helper-v1` §7, RH21):
//! - 1 = the original `k2-mail-helper` verbs;
//! - 2 = `version`/`usage`/`snapshot-data`/`restore-data`/`stop` (0.45.0);
//! - 3 = self-update + backup + `harden-store` + the `pg` namespace;
//! - 4 = `keep`;
//! - 5 = `daemon handoff-dropin install|remove` (runtime stage H, 0.46.0).
//! - 6 = the App runtime's `apps` namespace (box prep, runtime slice 2;
//!   the engine install and per-App nft rules, slice 3) + `pg hba-app`
//!   (0.46.1, vs-live 2 AR38). All of it ships together in 0.46.1, behind
//!   the preview; anything added after a 6 build ships needs 7.
//! - 7 = Sew's `engine sew` namespace (Sew S29, K11): stage / install /
//!   upgrade / rollback / uninstall / purge, units, stdin-JSON config,
//!   master-key rotation and the media sysctl drop-in. The daemon gates it
//!   on `protocol >= 7 && namespaces.sew == true` ([`SEW_MIN_PROTOCOL`]).
//!   Shipped in 0.46.0.
//! - 8 = every root-helper change 0.46.1 makes, in one bump
//!   (plan-0461-lanes Q5, renumbered once 0.46.0 shipped 7 for Sew): lane
//!   1's wall verbs, lane P's `apps podman install|uninstall`, and Sew's
//!   licence notices (`engine sew install-bin`, `upgrade` and
//!   `media-install` also put the pinned tarball's `LICENSE`, `NOTICE` and
//!   `THIRD_PARTY_NOTICES.md` under [`crate::sew::SEW_DOC_DIR`] /
//!   [`crate::sew::SEW_MEDIA_DOC_DIR`]), plus Sew's upgrade contract
//!   (2026-10-17): `engine sew upgrade` hands the installed Sew the pinned
//!   tarball's extracted `sew` member (`--binary`, sha256 = the pin's
//!   `binary_sha256`) instead of the tarball, a non-zero Sew exit answers a
//!   `reason`, and `engine sew media upgrade` (new) upgrades the voice
//!   engine through the NEW core; a rollback mirrors it (`engine sew media
//!   rollback`: the OLD core reinstalls its release's engine from the
//!   tarballs the helper keeps under [`crate::sew::SEW_KEEP_DIR`];
//!   `stage-media` keeps an older release's engine; status lists
//!   `staged.keptMedia`), the `front` namespace (front443:
//!   `front install|remove|status`, the box :443 socket held for the
//!   daemon, gated on `namespaces.front`, [`FRONT_MIN_PROTOCOL`]) and
//!   `turn_tls: "passthrough"` in the Sew media requests. Anything after
//!   an 8 build ships needs 9.
//! - 9 = every root-helper change 0.46.3 makes, in one bump, shared by
//!   every lane: `helper cli-refresh` (the daemon's auto-heal refreshes a
//!   stale root-owned `/usr/local/bin/k2` to the CLI compiled into the
//!   helper; gated on this AND `namespaces.cli`,
//!   [`CLI_REFRESH_MIN_PROTOCOL`]) and the `pg` namespace's several-majors
//!   verbs (`namespaces.pgmajor`, [`PGMAJOR_MIN_PROTOCOL`],
//!   `prd-pg17-and-db-upgrade-v1` §15 S2): `clusters`, `add-major`,
//!   `ensure-cluster`, `start-conf`, `install-slice`, `psql --cluster`,
//!   `copy-roles`, `move-dump`, `move-restore`, `move-file-remove`,
//!   `allow-conn`, `drop-db`. Anything after a 9 build ships needs 10.
//! - 10 = every root-helper change 0.46.4 makes, in one bump, shared by
//!   every lane (the ONE place to add to it): the `creds` namespace
//!   (`prd-vault-gaps-v1` item 4, `k2 vault systemd-cred`): `creds status`,
//!   `creds put <cred>` (value on stdin), `creds bind|unbind <unit>
//!   <cred>`, `creds restart <unit>`, `creds remove <cred>`
//!   ([`crate::creds`]). The daemon gates it on this AND
//!   `namespaces.creds == true` ([`CREDS_MIN_PROTOCOL`]). Also the live
//!   dual-run verbs (`prd-app-pg-choice-dualrun-v1` §9,
//!   `namespaces.pgdual`, [`PGDUAL_MIN_PROTOCOL`]): `pg logical-conf`,
//!   `pg move-dump … --schema-only`, `pg move-restore … --keep-force-off`,
//!   `pg force-rls`, `pg allow-conn … quiesce-repl` and `pg dual
//!   setup-source|subscribe|detach|teardown|status` ([`crate::pg_dual`]),
//!   plus the `pg_hba.conf` replication guard line. Another 0.46.4
//!   lane that needs a helper change joins 10 here and adds its own
//!   namespace flag; never 11 before 10 ships. Anything after a 10 build
//!   ships needs 11.
//! - 11 = every root-helper change 0.46.6 makes, in one bump, shared by
//!   every lane (the ONE place to add to it; 0.46.5 shipped 10 unchanged):
//!   `engine sew install reconfigure` (`sew install --reconfigure` after an
//!   upgrade from Sew 0.3.0, Sew 2026-10-27) and `engine sew systemctl
//!   reset-failed` (`k2 hostchat restart`), both under
//!   `namespaces.sewreconf`, [`SEW_RECONFIGURE_MIN_PROTOCOL`]; and `engine sew rollback
//!   accept-data-loss <bundle>` (the person-only emergency rollback across a schema change)
//!   under `namespaces.sewrbloss`. Another 0.46.6 lane that needs a
//!   helper change (e.g. App custom domains' :80 listener) joins 11 here
//!   with its own namespace flag; never 12 before 11 ships.
//! - 12 = every root-helper change 0.46.8 makes, in one bump, shared by
//!   every lane (the ONE place to add to it; 11 shipped in 0.46.6 and 0.46.7
//!   shipped it unchanged): the :80 front for custom domains Path B / PB-8
//!   (`front http install|remove|status`: the canned `k2-front-80.socket`
//!   handed to the daemon like :443's), under `namespaces.front80`,
//!   [`FRONT80_MIN_PROTOCOL`]; the voice tunnel's new `MediaRequest` keys
//!   `relay_only` and `bind_v4` (voice rooms PRD §6.6 M9, Sew SW-9; an 11
//!   helper refuses any unknown key) under `namespaces.sewtunnel`,
//!   [`SEW_TUNNEL_MIN_PROTOCOL`]; and `engine sew mirror-dir` (the keyring
//!   mirror folder `<ship>/sew-keyring-<install id>/`, created `sew:sew 0700`,
//!   SW-8) under `namespaces.sewmirror`, [`SEW_MIRROR_DIR_MIN_PROTOCOL`].
//!   Another 0.46.8 lane that needs a helper change joins 12 here with its own
//!   namespace flag; never 13 before 12 ships.
//! - 13 = every root-helper change 0.46.9 makes, in one bump, shared by
//!   every lane (the ONE place to add to it; 12 shipped in 0.46.8):
//!   `engine sew box-backup` (read-only: the box backup client's
//!   `/etc/k2-backup/paths` and `excludes` and whether `k2-backup.timer` is
//!   enabled, so `k2 hostchat ship box-backup` can clear
//!   `k2_backup_offbox_none` only on evidence; never the client's `env`, no
//!   caller path), under `namespaces.sewboxbackup`,
//!   [`SEW_BOX_BACKUP_MIN_PROTOCOL`]. Another 0.46.9 lane that needs a
//!   helper change joins 13 here with its own namespace flag; never 14
//!   before 13 ships.
//! - 14 = every root-helper change 0.46.10 makes, in one bump, shared by
//!   every lane (the ONE place to add to it; 13 shipped in 0.46.9): the
//!   voice tunnel move's clears of direct mode's leftovers, two new
//!   `MediaRequest` keys, `bind_v6` (only `""`) and `clear_node_ip` (the
//!   helper adds `--node-ip ''` to `sew media install`'s argv; Sew 0.8.2
//!   takes no empty `node_ip` in its JSON), both only on a relay-only
//!   passthrough request (a 13 helper refuses either key as unknown), under
//!   `namespaces.sewtunnelclear`, [`SEW_TUNNEL_CLEAR_MIN_PROTOCOL`]. Another
//!   0.46.10 lane that needs a helper change joins 14 here with its own
//!   namespace flag; never 15 before 14 ships.
//! - 15 = every root-helper change 0.46.11 makes, in one bump, shared by
//!   every lane (the ONE place to add to it; 14 shipped in 0.46.10): named
//!   Postgres clusters (`prd-named-pg-clusters-v1`, [`crate::pg_named`]):
//!   `pg ensure-cluster <M>/<name> [<port>] [--wal-archive]`, `pg psql
//!   --cluster <M>/<name>`, `pg systemctl start|restart|stop|is-active
//!   <M>/<name>`, `pg clusters` rows' `k2Named` / `systemId` /
//!   `walSpoolBytes`; and per-App database ports in the `k2app` table
//!   (`apps nft apply … per-app` renders `k2app_v6`, `apps nft app … --db
//!   <ports>|none`), whose band form becomes daemon-only. All under
//!   `namespaces.pgnamed`, [`PGNAMED_MIN_PROTOCOL`].
//!   Also Sew's recorder install (K-a, `k2 hostchat recording`):
//!   `engine sew recording stage|install|status|plan|upgrade|uninstall`
//!   ([`crate::sew_recording`]: the pinned `sew-recorder` and
//!   `sew-transcriber` tarballs and the pinned speech model staged by
//!   sha256, the model name as JSON on stdin, Sew's own `sew recording …`
//!   steps with `--i-am-k2`), under `namespaces.sewrecording`,
//!   [`SEW_RECORDING_MIN_PROTOCOL`]; a 14 helper refuses that argv. In the
//!   same namespace, `engine sew config` takes a fifth key,
//!   `recording.consent_prompt_timeout_ms` (the K5 rooms' notice timeout;
//!   a 14 helper refuses it as unknown).
//!   Another 0.46.11 lane that needs a helper change joins 15 here with its
//!   own namespace flag; never 16 before 15 ships.
//! - 16 = every root-helper change 0.46.12 makes, in one bump, shared by
//!   every lane (the ONE place to add to it; 15 shipped in 0.46.11): the
//!   Linux virtual desktop's `desktop packages install`
//!   (`prd-linux-virtual-desktop-v1` L5, LD-13; [`crate::desktop`]): Xvfb,
//!   IceWM and a DejaVu font from the closed list for the box's package
//!   manager, simulated first, never a removal, daemon-only. Under
//!   `namespaces.desktop`, [`DESKTOP_MIN_PROTOCOL`]; a 15 helper refuses
//!   the argv, so the daemon prints the manual command
//!   ([`crate::desktop::manual_command`]) instead. Another 0.46.12 lane
//!   that needs a helper change joins 16 here with its own namespace flag;
//!   never 17 before 16 ships.
//! - 17 = every root-helper change 0.46.14 makes, in one bump, shared by
//!   every lane (the ONE place to add to it; 16 shipped in 0.46.12 and
//!   0.46.13 shipped it unchanged): Stalwart's tree readable by Stalwart
//!   alone. `mail mkdir config|data|log` makes (and leaves) those dirs
//!   `0750`, the canned hardening drop-in carries `UMask=0027`, `mail
//!   tighten config|data|log` clears group write and every bit for others
//!   on an existing tree (dirs `0750`, files `mode & 0o750`), and `mail
//!   store-state` answers whether `config.json` and the store exist (the
//!   daemon user can no longer see into the tree). Under
//!   `namespaces.mailmodes`, [`MAIL_MODES_MIN_PROTOCOL`]; a 16 helper
//!   refuses both verbs, so the daemon leaves the tree as it is until the
//!   helper updates. Another 0.46.14 lane that needs a helper change joins
//!   17 here with its own namespace flag; never 18 before 17 ships.
//! - 18 = every root-helper change 0.46.17 makes, in one bump, shared by
//!   every lane (the ONE place to add to it; 17 shipped in 0.46.14 and
//!   0.46.15 and 0.46.16 shipped it unchanged): `pg wal-archive
//!   <M>-<name> on|off`, WAL archiving turned on or off on an existing
//!   named cluster the helper made (the same canned conf and spool as
//!   `ensure-cluster --wal-archive`; off removes the conf and keeps the
//!   spool; the record follows; a running cluster restarts). Under
//!   `namespaces.pgarchive`, [`PGARCHIVE_MIN_PROTOCOL`]; a 17 helper
//!   refuses the argv, so the daemon asks for the update before it sends
//!   it. 18 shipped in 0.46.17.
//! - 19 = the first release after 0.46.17, one bump shared by every lane
//!   (the ONE place to add to it; another lane joins 19 here with its own
//!   namespace flag):
//!   point-in-time restore of a named cluster
//!   (prd-app-supabase-compat-v1 §11.1, lane E), `pg basebackup
//!   <M>-<name>`, `pg backups <M>-<name>` (open, read-only), `pg
//!   restore-to <M>-<name> <new> <UTC stamp> [--drill]` (always a new
//!   cluster, never in place) and `pg drop-drill <M>-<name>` (only a
//!   throwaway cluster restore-to made), under `namespaces.pgrestore`,
//!   [`PGRESTORE_MIN_PROTOCOL`] ([`crate::pg_restore`]). The daemon gates
//!   on the flag, never on the number alone.
//!   Agent Isolation M1b (`crate::agent_cgroup`, held from
//!   0.46.17): `agents check` and `agents place <workspace id> <pid> <start
//!   time>`, the agent's cgroup made root-owned and the exec helper's
//!   process moved into it, under `namespaces.agentcg`,
//!   [`AGENTCG_MIN_PROTOCOL`]; an 18 helper refuses the argv, so the daemon
//!   runs the agents traceable only (identity unavailable). And Agent
//!   Isolation M2 B4 (`crate::agent_scope`), one
//!   root-owned systemd scope per agent session in K2's agent slices
//!   (`k2agents.slice` with `k2agents-open.slice` and
//!   `k2agents-fenced.slice`, each kept alive by an anchor), outside the
//!   daemon's unit. `agents scope <ws> <id> <pid> <start> <open|fenced>
//!   [mem=N] [cpu=N]` (the exec helper's process, the same checks as
//!   `agents place`, into `k2-agent-<ws>:<id>.scope` by
//!   `StartTransientUnit` as root, caps as numbers only), `agents adopt <ws>
//!   <id> <open|fenced>` (an old-layout `agents/a-<ws>` that lived through
//!   an update, every process into one new scope), `agents stop <ws> <id>`,
//!   `agents stop-all`, `agents layout` (report only, with the P1 probe run
//!   as the daemon's user), and `agents setup` / `agents teardown` (the
//!   slice and anchor units, the bus policy that denies the daemon's user
//!   systemd's process moves, and the daemon unit's `Delegate=no` drop-in:
//!   `crate::agent_scope_policy`). Under `namespaces.agentscope`,
//!   [`AGENTSCOPE_MIN_PROTOCOL`]; an 18 helper refuses the argv, so the
//!   daemon keeps M1b's layout (`agents place`).
//!   Never 20 before 19 ships. 19 shipped in 0.46.18.
//! - 20 = the first release after 0.46.18, one bump shared by every lane
//!   (the ONE place to add to it; another lane joins 20 here with its own
//!   namespace flag): `helper hosted-claim-remove`, the hosted first-owner
//!   claim marker ([`crate::paths::HOSTED_CLAIM_MARKER`]) removed once the
//!   daemon's claim is made. No argv beyond the verb, no stdin; it removes
//!   that one fixed file, refuses a link or anything but a regular file
//!   owned by root, and answers `absent` when it is already gone. Under
//!   `namespaces.hostedclaim`, [`HOSTED_CLAIM_MIN_PROTOCOL`]; a 19 helper
//!   refuses the argv, so the daemon files an owner notice instead (the
//!   claim itself still stands).
//!   Agent Isolation M2's nftables table, stage 1 (`crate::agent_nft`):
//!   `agents nft apply <daemon port> [<heartbeat port>]`, `agents nft
//!   remove` and `agents nft status`, all daemon class with `agents
//!   setup`'s caller check. One `inet k2agents_<uid>` table per daemon user
//!   for that user's sockets, replaced atomically (`nft -f`: the
//!   declarations, `flush table`, the rules), that drops nothing: K2 logs
//!   these connections (`k2agents: …`), counts them and accepts them. The
//!   helper records each named cgroup's inode at load
//!   (`/var/lib/k2-root-helper/agents-nft-<uid>.json`) and `status` says
//!   `logging`, `stale` or `missing`. Under `namespaces.agentnft`,
//!   [`AGENTNFT_MIN_PROTOCOL`]; a 19 helper refuses the argv, so the daemon
//!   reports the table off with the reason.
//!   Sew 0.11.7's upgrade from 0.11.5 or older: `engine sew recording
//!   set-model` (daemon class, no stdin): the staged pinned speech model to
//!   `sew recording set-model --model-file <staged> <name> --i-am-k2`, the
//!   staged model and every pinned licence file re-checked first, the
//!   licence files installed after Sew's success; under
//!   `namespaces.sewsetmodel`, [`SEW_SET_MODEL_MIN_PROTOCOL`] (a 19 helper
//!   refuses the argv, so the daemon leaves the recorder, transcriber and
//!   model as they are and says why). And `engine sew upgrade` across a
//!   release in [`crate::sew::SEW_UNITS_CHANGED`] first runs the staged new
//!   binary's `sew install --reconfigure` (no restart), so `sew upgrade`'s
//!   own restart applies the new units; its answer carries
//!   `unitsReconfigured`. Under `namespaces.sewunitsreconf`,
//!   [`SEW_UNITS_RECONF_MIN_PROTOCOL`] (a 19 helper upgrades without it and
//!   the daemon says the new units wait for `hostchat reconfigure`).
//!   Both of the helper's `sew install --reconfigure` runs (this one and
//!   `engine sew install reconfigure`, protocol 11) pass `--i-am-k2`: Sew
//!   guards `install --reconfigure` and refuses it (exit 3 `k2_managed`) on a
//!   box whose sew.toml carries the K2-managed marker without it. The
//!   requests and answers are unchanged. Each feature of 20 is gated on
//!   its own flag, never the number alone. 21 ships only with or after 20.
//! - 21 = on top of 20, in the same release (0.46.19): the SOC 2 report
//!   card's one root read (build pack `build-k5-report-card-r0-v1` §4.12,
//!   B-11), `compliance nft-input-policy` ([`crate::compliance`]):
//!   daemon-only, no argument, no stdin, no lock; the fixed `nft -j list
//!   chains` (64 KiB read cap, a 5 s timeout inside the helper, stderr
//!   discarded) parsed in the helper to the input base chains' family,
//!   table, name, hook and policy, plus the table names in
//!   `/proc/net/ip{,6}_tables_names`. Under `namespaces.compliance`,
//!   [`COMPLIANCE_MIN_PROTOCOL`]; a 20 helper (or older) refuses the argv,
//!   so the daemon never sends it and the card reads unknown ("older than
//!   this check"). Gated on its own flag, never the number alone. Never 22
//!   before 21 ships.
//! - 22 = 0.46.20: fenced sessions' terminal devices
//!   ([`crate::agent_devices`]). `agents scope … fenced` reads the session's
//!   own pty as root (`stat` of `/proc/<pid>/fd/0`), loads the cgroup device
//!   program for it and attaches it to the new scope's root-owned cgroup
//!   (`BPF_F_ALLOW_MULTI`); an attach that fails stops the scope and
//!   refuses. Its answer carries `"devices": "attached"` and the own pty.
//!   An open scope gets no program. New verb `agents empty <ws> <id>`
//!   (daemon class, the lock, like `agents stop`): `cgroup.kill` on the
//!   fenced scope's root-owned cgroup, then `cgroup.events` read until
//!   `populated 0` ([`crate::agent_devices::EMPTY_WAIT`] at most); answers
//!   `empty` (a cgroup already gone is empty). The daemon frees a fenced
//!   session's pty only after `empty` is true. Under `namespaces.agentttys`,
//!   [`crate::agent_devices::MIN_PROTOCOL`]; a 21 helper refuses `agents
//!   empty` and attaches nothing, so the daemon never sends it and fenced
//!   sessions get the shared mode. Gated on its own flag, never the number
//!   alone. Never 23 before 22 ships.
//! - 23 = 0.46.20: the kernel checks for agent sessions, experimental and
//!   off by default ([`crate::agent_badge`]). New verbs `agents badge
//!   enable|disable|status|load|check|allow` (daemon class) and the `badge`
//!   flag after `devices` on `agents scope … fenced`, which never refuses a
//!   scope. Available only where provisioning placed
//!   [`crate::agent_badge::MARKER`]; `disable` is never refused. Under
//!   `namespaces.agentbadge`, [`crate::agent_badge::MIN_PROTOCOL`]; a 22
//!   helper refuses the verbs and the flag, so the daemon sends neither.
//!   Gated on its own flag, never the number alone. Never 24 before 23 ships.
//!
//! - 24 = 0.46.20: the root owner reset
//!   ([`crate::owner_reset`]), `reset-owner-password <login>`. Not a
//!   catalog verb: a root-only entry the helper checks before the verb
//!   catalog (the daemon's sudo rule can't reach it), run by a person as
//!   `sudo /usr/local/libexec/k2-root-helper reset-owner-password <login>`
//!   from a shell outside K2's agents. It reads the new password on stdin
//!   (or asks on the terminal) and hands it to the daemon's own socket.
//!   Under `namespaces.ownerreset`, [`OWNER_RESET_MIN_PROTOCOL`]: the CLI
//!   checks the flag before it prints the command, and the daemon before
//!   it takes a reset; without it both say
//!   [`crate::owner_reset::HELPER_TOO_OLD`]. Gated on its own flag, never
//!   the number alone, so it works whether or not 23 ships with it.
//!
//! - 25 = the first bump after 0.46.20, shared by every lane in it (the
//!   ONE place to add to it; each lane adds its own namespace flag here:
//!   `exec`, `login`, `x11dir`). `sudo` for agents
//!   (`prd-agent-toolchains-v1`).
//!   `exec run` / `exec stop` ([`crate::rootexec`], `namespaces.exec`,
//!   [`EXEC_MIN_PROTOCOL`]): one root command the daemon asks for on an
//!   agent's behalf (an install, or a command a person allowed on a card),
//!   bound by a single-use nonce, in its own transient scope, with output
//!   caps, a timeout and a stop. `login set-password` / `login sudo-rule` /
//!   `login nopasswd` / `login status` ([`crate::login`],
//!   `namespaces.login`, [`LOGIN_MIN_PROTOCOL`]): the server user's own
//!   password (generated by the daemon, kept only in the owner's vault),
//!   the owner's sudo rule and the "Agents can use sudo without a
//!   password" drop-in.
//!   `desktop x11-dir` ([`crate::desktop::X11_SOCKET_DIR`],
//!   `namespaces.x11dir`, [`X11_DIR_MIN_PROTOCOL`]): `/tmp/.X11-unix` made
//!   root's 1777 when it is missing, so a Linux server's virtual desktop
//!   starts without an administrator. Daemon class, no argv beyond the
//!   verb, no stdin. A folder already root's and 1777 answers `present`; a
//!   link, a file, another account's folder or a root folder with another
//!   mode is refused and left alone; /tmp itself must be root's and
//!   sticky. A 24 helper refuses the argv, so the daemon never sends it
//!   there and says how to make the folder instead.
//!   Each gated on its own flag, never the number alone. Never 25 before
//!   24 ships; never 26 before 25 ships.
//! - 26 = 0.47.2, the agent walls' record mode (walls plan W-B2).
//!   Protocol numbers are given in landing order at integration, not
//!   reserved by lane: the next lane to land (the K5 Compliance ledger
//!   signer, say) takes the next free number. Two flags, each gated on
//!   its own and on
//!   [`AGENT_RECORD_MIN_PROTOCOL`], never the number alone:
//!   `namespaces.agentscope-record` ([`AGENTSCOPE_RECORD_NAMESPACE`]):
//!   `agents setup record` (the slices and anchors only: no bus policy, no
//!   drop-in, no restart) and `recordReady` in `agents layout`.
//!   `namespaces.agentbadge-record` ([`crate::agent_badge::RECORD_NAMESPACE`]):
//!   `record` and `sid=<session>` on `agents scope` (an open scope enrolled
//!   in the kernel checks' record mode: counted, never refused; a fenced
//!   scope is never record), `agents badge record-on`, the record counters
//!   and the owner's record off in `agents badge status`, the re-pinned
//!   `k2b_dev`, `k2b_unix_conn` and `k2b_unix_send` objects, and the
//!   root-only `k2-root-helper agents-record-off` (real uid 0 only, never a
//!   catalog verb). A 25 helper refuses every new argv, so the daemon sends
//!   none of it there.
//!
//! The first `k2-root-helper` build ships 3 and 4 together and answers 4.
//! Protocols are additive: a newer helper serves an older daemon.

use std::cmp::Ordering;
use std::fmt;

/// What this build of the helper speaks.
pub const PROTOCOL: u32 = 26;

/// `k2 hostmail upgrade` through the root helper. 4, not 2: the daemon's
/// table moves from 0.16.20 OR 0.16.10 (pin 0.16.25), so `install-bin`
/// must accept every upgrade source and `version` must list them
/// (`stalwartUpgradeFrom`) — the legacy mail helper's protocol 3. Every
/// root helper that does so answers 4 (the first root-helper build ships
/// with this table).
pub const UPGRADE_MIN_PROTOCOL: u32 = 4;
/// `helper self-update` / `self-rollback`.
pub const SELF_UPDATE_MIN_PROTOCOL: u32 = 3;
/// Backup B2 verbs (`backup …`).
pub const BACKUP_MIN_PROTOCOL: u32 = 3;
/// The `pg` namespace. Below it the daemon uses the legacy pg helper.
pub const PG_MIN_PROTOCOL: u32 = 3;
/// The vault keeper (`keep …`).
pub const KEEP_MIN_PROTOCOL: u32 = 4;
/// The daemon unit's hand-off drop-in (`daemon handoff-dropin …`).
pub const HANDOFF_MIN_PROTOCOL: u32 = 5;
/// The App runtime's `apps` namespace (box prep) and `pg hba-app` (0.46.1,
/// AR38). Helpers on the fleet answer ≤ 5, so the daemon treats them as
/// "no App verbs" until they self-update.
pub const APPS_MIN_PROTOCOL: u32 = 6;
/// Sew's `engine sew` namespace (Sew S29, K11). Gated on this AND the
/// `namespaces.sew` flag in `helper version` (protocol numbers on other
/// branches have collided before; the flag keeps them apart).
pub const SEW_MIN_PROTOCOL: u32 = 7;
/// `engine sew install reconfigure` (0.46.6). Gated on this AND
/// `namespaces.sewreconf == true` in `helper version`.
pub const SEW_RECONFIGURE_MIN_PROTOCOL: u32 = 11;
/// The voice tunnel's media keys (`relay_only`, `bind_v4`; 0.46.8, voice rooms
/// §6.6 M9). Gated on this AND
/// `namespaces.sewtunnel == true`: an older helper refuses the request.
pub const SEW_TUNNEL_MIN_PROTOCOL: u32 = 12;
/// The voice tunnel move's clears of direct mode's leftovers (`bind_v6`,
/// `clear_node_ip` → `--node-ip ''`; 0.46.10, Sew 0.8.2). Gated on this AND
/// `namespaces.sewtunnelclear == true`: a 13 helper refuses either key, so
/// the daemon asks for the update before it sends anything.
pub const SEW_TUNNEL_CLEAR_MIN_PROTOCOL: u32 = 14;
/// Named Postgres clusters and per-App database ports (0.46.11,
/// prd-named-pg-clusters-v1). Gated on this AND `namespaces.pgnamed ==
/// true`: a 14 helper refuses `<M>/<name>`, `per-app` and `--db` on argv,
/// so the daemon asks for the update before it sends any of them.
pub const PGNAMED_MIN_PROTOCOL: u32 = 15;
/// The virtual desktop's `desktop packages install` (0.46.12, L5). Gated on
/// this AND `namespaces.desktop == true`: below it the daemon prints
/// [`crate::desktop::manual_command`] and installs nothing.
pub const DESKTOP_MIN_PROTOCOL: u32 = 16;
/// Stalwart's tree readable by Stalwart alone (0.46.14): `mail tighten`,
/// `mail store-state`, `0750` from `mail mkdir` and `UMask=0027` in the
/// drop-in. Gated on this AND `namespaces.mailmodes == true`.
pub const MAIL_MODES_MIN_PROTOCOL: u32 = 17;
/// `pg wal-archive <M>-<name> on|off` (0.46.17): archiving on an existing
/// named cluster. Gated on this AND `namespaces.pgarchive == true`: a 17
/// helper refuses the argv.
pub const PGARCHIVE_MIN_PROTOCOL: u32 = 18;
/// `pg basebackup|backups|restore-to|drop-drill` on a named cluster
/// (protocol 19, lane E). Gated on this AND `namespaces.pgrestore == true`:
/// an 18 helper refuses the argv.
pub const PGRESTORE_MIN_PROTOCOL: u32 = 19;
/// `agents place <workspace id> <pid> <start time>` (Agent Isolation M1b,
/// held from 0.46.17 into 19): root-owned per-agent cgroups. Gated on this
/// AND `namespaces.agentcg == true`: below it the daemon reports agent
/// identity unavailable (sessions traceable only).
pub const AGENTCG_MIN_PROTOCOL: u32 = 19;
/// `agents scope|adopt|stop|stop-all|layout|setup|teardown` (Agent Isolation
/// M2 B4): root-owned per-session scopes in K2's agent slices. Gated on
/// this AND `namespaces.agentscope == true`: below it the daemon keeps
/// M1b's `agents place` layout.
pub const AGENTSCOPE_MIN_PROTOCOL: u32 = 19;
/// `helper hosted-claim-remove` (protocol 20): the hosted first-owner claim
/// marker removed after the claim. Gated on this AND
/// `namespaces.hostedclaim == true`: a 19 helper refuses the argv, so the
/// daemon files an owner notice that the marker is still there.
pub const HOSTED_CLAIM_MIN_PROTOCOL: u32 = 20;
/// `agents nft apply|remove|status` (Agent Isolation M2, the log-only
/// `inet k2agents_<uid>` table, 0.46.19). Gated on this AND `namespaces.agentnft
/// == true`: below it the daemon reports the table off with the reason and
/// changes nothing else.
pub const AGENTNFT_MIN_PROTOCOL: u32 = 20;
/// `engine sew recording set-model` (protocol 20, Sew 0.11.7's new speech
/// model file). Gated on this AND `namespaces.sewsetmodel == true`.
pub const SEW_SET_MODEL_MIN_PROTOCOL: u32 = 20;
/// `engine sew upgrade` reconfigures Sew's units with the new binary first
/// when the upgrade crosses [`crate::sew::SEW_UNITS_CHANGED`] (protocol 20).
/// Gated on this AND `namespaces.sewunitsreconf == true`.
pub const SEW_UNITS_RECONF_MIN_PROTOCOL: u32 = 20;
/// `compliance nft-input-policy` (protocol 21, build pack §4.12): the SOC 2
/// report card's Linux firewall read, one above the queue's 20. Gated on
/// this AND `namespaces.compliance == true`: below it (a 20 helper too) the
/// daemon never calls the op and `encryption.firewall` reads unknown
/// ("older than this check").
pub const COMPLIANCE_MIN_PROTOCOL: u32 = 21;
/// The root owner reset's root-only entry (protocol 24, 0.46.20). Gated on
/// this AND `namespaces.ownerreset == true` ([`crate::owner_reset`]).
pub const OWNER_RESET_MIN_PROTOCOL: u32 = 24;

/// `exec run` / `exec stop` (protocol 25, 0.47.2): a root command for an
/// agent's `sudo`. Gated on `namespaces.exec`, never the number alone.
pub const EXEC_MIN_PROTOCOL: u32 = 25;

/// The `login` verbs (protocol 25, 0.47.2): the server user's password, the
/// owner's sudo rule and the agents' no-password drop-in. Gated on
/// `namespaces.login`, never the number alone.
pub const LOGIN_MIN_PROTOCOL: u32 = 25;

/// `desktop x11-dir` (protocol 25): `/tmp/.X11-unix` made when missing.
/// Gated on this AND `namespaces.x11dir == true`: below it the daemon
/// says how to make the folder by hand and sends nothing.
pub const X11_DIR_MIN_PROTOCOL: u32 = 25;
/// The agent walls' record mode (protocol 26): `agents setup record`,
/// `recordReady`, and the kernel checks' record mode. Gated on this AND the
/// flag of the part used ([`AGENTSCOPE_RECORD_NAMESPACE`],
/// [`crate::agent_badge::RECORD_NAMESPACE`]).
pub const AGENT_RECORD_MIN_PROTOCOL: u32 = 26;
/// The flag for `agents setup record` and `recordReady` (protocol 26).
pub const AGENTSCOPE_RECORD_NAMESPACE: &str = "agentscope-record";
/// Sew's recorder install (`engine sew recording …`, 0.46.11 K-a). Gated on
/// this AND `namespaces.sewrecording == true`: a 14 helper refuses the argv.
pub const SEW_RECORDING_MIN_PROTOCOL: u32 = 15;
/// `engine sew mirror-dir` (0.46.8, SW-8 keyring mirror folder). Gated on
/// this AND `namespaces.sewmirror == true`.
pub const SEW_MIRROR_DIR_MIN_PROTOCOL: u32 = 12;
/// `engine sew box-backup` (0.46.9: what the box backup client carries,
/// read-only). Gated on this AND `namespaces.sewboxbackup == true`.
pub const SEW_BOX_BACKUP_MIN_PROTOCOL: u32 = 13;
/// `apps podman install|uninstall` (K2's Podman 5 bundle, 0.46.1 lane P).
/// Rides 0.46.1's one helper bump, 8 (7 shipped in 0.46.0 for Sew).
pub const PODMAN_INSTALL_MIN_PROTOCOL: u32 = 8;
/// front443's `front install|remove|status` (0.46.1). Gated on this AND
/// `namespaces.front == true` in `helper version`, the way Sew is.
pub const FRONT_MIN_PROTOCOL: u32 = 8;
/// The :80 front (`front http install|remove|status`, 0.46.8, PB-8). Gated
/// on this AND `namespaces.front80 == true` in `helper version`.
pub const FRONT80_MIN_PROTOCOL: u32 = 12;
/// `helper cli-refresh` (0.46.3). Gated on this AND `namespaces.cli == true`
/// in `helper version`, the way Sew and front are.
pub const CLI_REFRESH_MIN_PROTOCOL: u32 = 9;
/// Postgres majors side by side (prd-pg17-and-db-upgrade-v1 rev 2, 0.46.3):
/// `pg clusters`, `pg add-major`, `pg ensure-cluster`, `pg psql --cluster
/// <M>` and the move verbs. 0.46.3's one helper bump (8 → 9), shared by
/// every lane. Gated on this AND `namespaces.pgmajor == true`.
pub const PGMAJOR_MIN_PROTOCOL: u32 = 9;
/// `k2 vault systemd-cred` (prd-vault-gaps-v1 item 4, 0.46.4): the `creds`
/// namespace. 0.46.4's one helper bump (9 → 10), shared by every lane.
/// Gated on this AND `namespaces.creds == true`.
pub const CREDS_MIN_PROTOCOL: u32 = 10;
/// Live dual-run (prd-app-pg-choice-dualrun-v1 §9, 0.46.4): joins 10 (never
/// 11 before 10 ships). Gated on this AND `namespaces.pgdual == true`; a
/// helper without it answers `--live` with `helper_old` and keeps the copy
/// path.
pub const PGDUAL_MIN_PROTOCOL: u32 = 10;

pub const HELPER_NAME: &str = "k2-root-helper";

/// A plain `x.y.z` release version, or a release candidate `x.y.z-rc.N`
/// (0.47.5: a test release under its own tag, before x.y.z is spent).
/// Anything else is refused: a version becomes part of a URL, a trusted
/// comment and an anti-rollback compare. The fourth field is the rc's N,
/// 0 for a release; the order is SemVer's: x.y.z-rc.1 < x.y.z-rc.2 < x.y.z.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Semver(pub u32, pub u32, pub u32, pub u32);

impl Semver {
    pub fn parse(s: &str) -> Option<Self> {
        let (core, rc) = match s.split_once("-rc.") {
            Some((c, n)) => (c, part(n).filter(|n| *n > 0)?),
            None => (s, 0),
        };
        let mut it = core.split('.');
        let a = part(it.next()?)?;
        let b = part(it.next()?)?;
        let c = part(it.next()?)?;
        if it.next().is_some() {
            return None;
        }
        Some(Self(a, b, c, rc))
    }

    /// A release candidate (x.y.z-rc.N).
    pub fn is_rc(&self) -> bool {
        self.3 != 0
    }
}

fn part(p: &str) -> Option<u32> {
    if p.is_empty() || p.len() > 6 || !p.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if p.len() > 1 && p.starts_with('0') {
        return None;
    }
    p.parse().ok()
}

impl Ord for Semver {
    fn cmp(&self, o: &Self) -> Ordering {
        // A release (rc 0) sorts above every one of its release candidates.
        let rank = |rc: u32| if rc == 0 { u64::MAX } else { u64::from(rc) };
        (self.0, self.1, self.2, rank(self.3)).cmp(&(o.0, o.1, o.2, rank(o.3)))
    }
}
impl PartialOrd for Semver {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl fmt::Display for Semver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)?;
        if self.3 != 0 {
            write!(f, "-rc.{}", self.3)?;
        }
        Ok(())
    }
}

/// The arches the helper ships for.
pub fn arch_ok(arch: &str) -> bool {
    matches!(arch, "x86_64" | "aarch64")
}

/// The marker needle, decoded at runtime so the full prefix appears in a
/// binary only inside the one embedded marker (§9.1). Stored shifted by
/// one byte; `black_box` keeps the optimizer from folding it back into a
/// literal (a plain `concat()` of two pieces was folded — caught by the
/// release-binary marker count).
pub fn marker_prefix() -> String {
    let shifted: &[u8] = std::hint::black_box(b"L3`SPPU`IFMQFS`CVJME!w>");
    shifted.iter().map(|b| (b - 1) as char).collect()
}

/// `K2_ROOT_HELPER_BUILD v=<semver> proto=<n> arch=<arch>;`
pub fn format_marker(version: &str, protocol: u32, arch: &str) -> String {
    format!("{}{version} proto={protocol} arch={arch};", marker_prefix())
}

/// One parsed build marker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Marker {
    pub version: Semver,
    pub protocol: u32,
    pub arch: String,
}

/// Every marker in `bytes`. `Err` when any occurrence of the prefix does
/// not parse as a whole marker (a truncated or doctored marker is never
/// skipped).
pub fn find_markers(bytes: &[u8]) -> Result<Vec<Marker>, &'static str> {
    let needle = marker_prefix();
    let needle = needle.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i + needle.len() <= bytes.len() {
        if &bytes[i..i + needle.len()] != needle {
            i += 1;
            continue;
        }
        let rest = &bytes[i + needle.len()..];
        let end = rest
            .iter()
            .take(64)
            .position(|&b| b == b';')
            .ok_or("marker not terminated")?;
        let body = std::str::from_utf8(&rest[..end]).map_err(|_| "marker not utf-8")?;
        out.push(parse_marker_body(body).ok_or("marker malformed")?);
        i += needle.len() + end + 1;
    }
    Ok(out)
}

fn parse_marker_body(body: &str) -> Option<Marker> {
    let mut it = body.split(' ');
    let version = Semver::parse(it.next()?)?;
    let protocol = it.next()?.strip_prefix("proto=")?;
    let arch = it.next()?.strip_prefix("arch=")?;
    if it.next().is_some() || !arch_ok(arch) {
        return None;
    }
    if protocol.is_empty() || protocol.len() > 4 || !protocol.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(Marker {
        version,
        protocol: protocol.parse().ok()?,
        arch: arch.to_string(),
    })
}

/// ELF `e_machine` for an arch name.
pub fn elf_machine(arch: &str) -> Option<u16> {
    match arch {
        "x86_64" => Some(62),
        "aarch64" => Some(183),
        _ => None,
    }
}

/// A 64-bit little-endian ELF for `arch`.
pub fn elf_matches(bytes: &[u8], arch: &str) -> bool {
    let Some(want) = elf_machine(arch) else {
        return false;
    };
    bytes.len() >= 64
        && &bytes[0..4] == b"\x7fELF"
        && bytes[4] == 2 // ELFCLASS64
        && bytes[5] == 1 // little-endian
        && u16::from_le_bytes([bytes[18], bytes[19]]) == want
}

#[cfg(test)]
mod tests {
    use super::*;

    /// AR38: 5 is the hand-off drop-in, 6 is the App runtime's namespace,
    /// 7 is Sew's `engine sew` (0.46.0), 8 is every 0.46.1 helper change
    /// (wall verbs, Podman install, Sew's notices). This build answers 8;
    /// the Sew verbs and the apps verbs are still in the catalog
    /// (protocols are additive).
    #[test]
    fn protocol_numbers_follow_ar38() {
        assert_eq!(HANDOFF_MIN_PROTOCOL, 5);
        assert_eq!(APPS_MIN_PROTOCOL, 6);
        assert_eq!(SEW_MIN_PROTOCOL, 7);
        assert_eq!(PROTOCOL, 26, "protocol 26 = 0.47.2's agent walls record mode (agentscope-record, agentbadge-record); 25 = the first bump after 0.46.20, shared by its lanes, one namespace flag each (exec, login: sudo for agents; x11dir: desktop x11-dir); 24 = 0.46.20's root owner reset (on top of 22 and 23); 23 = the kernel checks (experimental, off by default) in 0.46.20; 22 = fenced sessions' terminal devices in 0.46.20 (the device program on every fenced scope, and agents empty); 21 = the report card's compliance nft-input-policy, on top of 20 in 0.46.19; 20 = the first bump after 0.46.18 (the hosted-claim marker's removal, and the log-only agents nft table); 19 = 0.46.18's (point-in-time restore of a named cluster, and Agent Isolation M2 B4's scopes); 18 = 0.46.17's (archiving on an existing named cluster)");
        assert_eq!(AGENT_RECORD_MIN_PROTOCOL, 26, "the walls' record mode is protocol 26 (W-B2), never below");
        assert_eq!(crate::agent_badge::RECORD_MIN_PROTOCOL, AGENT_RECORD_MIN_PROTOCOL);
        assert!(AGENT_RECORD_MIN_PROTOCOL > OWNER_RESET_MIN_PROTOCOL && AGENT_RECORD_MIN_PROTOCOL <= PROTOCOL);
        assert_eq!((AGENTSCOPE_RECORD_NAMESPACE, crate::agent_badge::RECORD_NAMESPACE), ("agentscope-record", "agentbadge-record"));
        assert!(crate::verbs::catalog().iter().any(|v| v.argv() == ["agents", "setup", "record"]), "protocol 26 carries agents setup record");
        assert!(crate::verbs::catalog().iter().any(|v| v.argv() == ["agents", "badge", "record-on"]), "protocol 26 carries agents badge record-on");
        assert!(crate::verbs::catalog().iter().any(|v| v.argv().last().is_some_and(|a| a == "record")), "protocol 26 carries record on agents scope");
        assert!(crate::verbs::catalog().iter().any(|v| v.argv().last().is_some_and(|a| a.starts_with("sid="))), "protocol 26 carries sid= on agents scope");
        assert_eq!(HOSTED_CLAIM_MIN_PROTOCOL, 20, "helper hosted-claim-remove joins the bump after 0.46.18");
        assert!(
            crate::verbs::catalog().iter().any(|v| v.argv() == ["helper", "hosted-claim-remove"]),
            "protocol 20 carries helper hosted-claim-remove"
        );
        assert_eq!(AGENTNFT_MIN_PROTOCOL, 20, "the agents nft table joins the bump after 0.46.18");
        const {
            assert!(AGENTNFT_MIN_PROTOCOL > AGENTSCOPE_MIN_PROTOCOL);
            assert!(AGENTNFT_MIN_PROTOCOL <= PROTOCOL);
        }
        for argv in [&["agents", "nft", "apply", "41234"][..], &["agents", "nft", "remove"][..], &["agents", "nft", "status"][..]] {
            assert!(crate::verbs::catalog().iter().any(|v| v.argv() == argv), "protocol 20 carries {argv:?}");
        }
        assert_eq!(COMPLIANCE_MIN_PROTOCOL, 21, "the report card's nft read is protocol 21, never 20");
        // Run-time asserts, not const: a bite that lowers the op to 20 must
        // fail this test, not the build.
        assert!(COMPLIANCE_MIN_PROTOCOL > HOSTED_CLAIM_MIN_PROTOCOL, "the report card's read is above 20's claim marker");
        assert!(COMPLIANCE_MIN_PROTOCOL > AGENTNFT_MIN_PROTOCOL, "the report card's read is above 20's agents table");
        assert!(COMPLIANCE_MIN_PROTOCOL > SEW_SET_MODEL_MIN_PROTOCOL, "the report card's read is above 20's Sew set-model");
        assert!(COMPLIANCE_MIN_PROTOCOL > SEW_UNITS_RECONF_MIN_PROTOCOL, "the report card's read is above 20's Sew units reconfigure");
        assert!(COMPLIANCE_MIN_PROTOCOL <= PROTOCOL, "this build speaks the report card's read");
        assert!(
            crate::verbs::catalog().iter().any(|v| v.argv() == ["compliance", "nft-input-policy"]),
            "protocol 21 carries compliance nft-input-policy"
        );
        assert_eq!(crate::agent_devices::MIN_PROTOCOL, 22, "fenced sessions' terminal devices are protocol 22, never 21");
        assert!(crate::agent_devices::MIN_PROTOCOL > COMPLIANCE_MIN_PROTOCOL, "above 21's report card read");
        assert!(crate::agent_devices::MIN_PROTOCOL <= PROTOCOL, "this build speaks it");
        assert_eq!(crate::agent_devices::NAMESPACE, "agentttys");
        assert_eq!(crate::agent_badge::MIN_PROTOCOL, 23, "the kernel checks are protocol 23, never 22");
        assert!(crate::agent_badge::MIN_PROTOCOL > crate::agent_devices::MIN_PROTOCOL, "above 22's terminal devices");
        assert!(crate::agent_badge::MIN_PROTOCOL <= PROTOCOL, "this build speaks it");
        assert_eq!(crate::agent_badge::NAMESPACE, "agentbadge");
        assert!(crate::verbs::catalog().iter().any(|v| v.argv() == ["agents", "badge", "disable"]), "protocol 23 carries agents badge");
        assert!(
            crate::verbs::catalog().iter().any(|v| v.argv() == ["agents", "empty", "ws-1", "0123456789abcdef"]),
            "protocol 22 carries agents empty"
        );
        assert_eq!(PGRESTORE_MIN_PROTOCOL, 19, "pg basebackup / restore-to join the bump after 0.46.17");
        for argv in [
            &["pg", "basebackup", "17-feedback"][..],
            &["pg", "backups", "17-feedback"][..],
            &["pg", "restore-to", "17-feedback", "fb_drill", "20261122T101500Z", "--drill"][..],
            &["pg", "drop-drill", "17-fb_drill"][..],
        ] {
            assert!(crate::verbs::catalog().iter().any(|v| v.argv() == argv), "protocol 19 carries {argv:?}");
        }
        assert_eq!(AGENTSCOPE_MIN_PROTOCOL, 19, "the agent scopes are protocol 19");
        for tail in ["stop-all", "layout", "setup", "teardown"] {
            assert!(
                crate::verbs::catalog().iter().any(|v| v.argv() == ["agents", tail]),
                "protocol 19 carries agents {tail}"
            );
        }
        assert_eq!(PGARCHIVE_MIN_PROTOCOL, 18, "pg wal-archive joins 0.46.17's one bump");
        assert!(
            crate::verbs::catalog().iter().any(|v| v.argv() == ["pg", "wal-archive", "17-feedback", "off"]),
            "protocol 18 carries pg wal-archive"
        );
        assert_eq!(MAIL_MODES_MIN_PROTOCOL, 17, "mail tighten / store-state join 0.46.14's one bump");
        for argv in [&["mail", "tighten", "data"][..], &["mail", "store-state"][..]] {
            assert!(
                crate::verbs::catalog().iter().any(|v| v.argv() == argv),
                "protocol 17 carries {argv:?}"
            );
        }
        assert_eq!(DESKTOP_MIN_PROTOCOL, 16, "the desktop packages join 0.46.12's one bump");
        assert_eq!(X11_DIR_MIN_PROTOCOL, 25, "desktop x11-dir is the first bump after 0.46.20, never 24 (0.46.20's helpers refuse it)");
        assert!(X11_DIR_MIN_PROTOCOL > OWNER_RESET_MIN_PROTOCOL, "above 0.46.20's last number");
        assert!(X11_DIR_MIN_PROTOCOL <= PROTOCOL, "this build serves it");
        assert!(
            crate::verbs::catalog().iter().any(|v| v.argv() == ["desktop", "x11-dir"]),
            "protocol 25 carries desktop x11-dir"
        );
        assert!(
            crate::verbs::catalog().iter().any(|v| v.argv() == ["desktop", "packages", "install"]),
            "protocol 16 carries desktop packages install"
        );
        assert_eq!(PGNAMED_MIN_PROTOCOL, 15, "named clusters join 0.46.11's one bump");
        assert_eq!(SEW_RECORDING_MIN_PROTOCOL, 15, "the recorder install joins 0.46.11's one bump");
        for tail in ["stage", "install", "status", "plan", "upgrade", "uninstall"] {
            assert!(
                crate::verbs::catalog().iter().any(|v| v.argv() == ["engine", "sew", "recording", tail]),
                "protocol 15 carries engine sew recording {tail}"
            );
        }
        assert_eq!(SEW_TUNNEL_CLEAR_MIN_PROTOCOL, 14, "the tunnel move's clears join 0.46.10's one bump");
        assert_eq!(SEW_BOX_BACKUP_MIN_PROTOCOL, 13, "box-backup joins 0.46.9's one bump");
        assert!(
            crate::verbs::catalog().iter().any(|v| v.argv() == ["engine", "sew", "box-backup"]),
            "protocol 13 carries engine sew box-backup"
        );
        assert_eq!(FRONT80_MIN_PROTOCOL, 12, "the :80 front joins 0.46.8's one bump");
        assert_eq!(SEW_RECONFIGURE_MIN_PROTOCOL, 11, "Sew reconfigure joins 0.46.6's one bump");
        assert_eq!(SEW_TUNNEL_MIN_PROTOCOL, 12, "the voice tunnel joins 0.46.8's one bump");
        assert_eq!(SEW_MIRROR_DIR_MIN_PROTOCOL, 12, "mirror-dir joins 0.46.8's one bump; never its own");
        assert!(
            crate::verbs::catalog().iter().any(|v| v.argv() == ["engine", "sew", "mirror-dir"]),
            "protocol 12 carries engine sew mirror-dir"
        );
        assert_eq!(CREDS_MIN_PROTOCOL, 10, "creds joins 0.46.4's one bump; never 11 before 10 ships");
        let creds: Vec<_> = crate::verbs::catalog().into_iter().filter(|v| v.namespace() == "creds").collect();
        assert_eq!(creds.len(), 6, "creds status|put|bind|unbind|restart|remove: {creds:?}");
        assert_eq!(CLI_REFRESH_MIN_PROTOCOL, 9);
        assert_eq!(PGMAJOR_MIN_PROTOCOL, 9, "the majors verbs join 0.46.3's one bump; never 10");
        let pgmajor: Vec<_> = crate::verbs::catalog()
            .into_iter()
            .filter(|v| {
                let a = v.argv();
                a[0] == "pg"
                    && matches!(
                        a[1].as_str(),
                        "clusters"
                            | "add-major"
                            | "ensure-cluster"
                            | "start-conf"
                            | "install-slice"
                            | "copy-roles"
                            | "move-dump"
                            | "move-restore"
                            | "move-file-remove"
                            | "allow-conn"
                            | "drop-db"
                    )
            })
            .collect();
        assert!(pgmajor.len() >= 11, "{pgmajor:?}");
        let sew: Vec<_> = crate::verbs::catalog()
            .into_iter()
            .filter(|v| v.namespace() == "sew")
            .collect();
        assert!(!sew.is_empty(), "protocol 8 without any engine sew verb");
        assert_eq!(FRONT_MIN_PROTOCOL, 8, "front joins 0.46.1's protocol 8; never its own bump");
        let front: Vec<_> = crate::verbs::catalog()
            .into_iter()
            .filter(|v| v.namespace() == "front")
            .collect();
        assert_eq!(front.len(), 6, "front install|remove|status, and front http's three (protocol 12)");
        let apps: Vec<_> = crate::verbs::catalog()
            .into_iter()
            .filter(|v| v.namespace() == "apps")
            .collect();
        for needed in [
            &["apps", "status"][..],
            &["apps", "ensure-user"],
            &["apps", "subid"],
            &["apps", "linger", "on"],
            &["apps", "delegate", "on"],
            &["apps", "io-cost", "on"],
            &["apps", "reserve-ports", "on"],
            &["apps", "nft", "apply", "38600-38899", "38900-38999", "5432-5449"],
            &["apps", "process-unit", "on"],
            &["apps", "packages", "install"],
            &["apps", "unprep"],
        ] {
            let v = crate::verbs::Verb::parse(needed).expect("apps verb parses");
            assert!(apps.contains(&v), "{needed:?} missing from the catalog");
        }
    }

    /// Lane P's verbs need 8: a 7 helper (0.46.0, Sew) or older refuses
    /// them (unknown argv), so the daemon must not ask one.
    #[test]
    fn podman_verbs_ride_protocol_8() {
        assert_eq!(PODMAN_INSTALL_MIN_PROTOCOL, 8);
        // Checked when the test compiles (the constants never change at run time).
        const {
            assert!(PODMAN_INSTALL_MIN_PROTOCOL <= PROTOCOL);
            assert!(PODMAN_INSTALL_MIN_PROTOCOL > SEW_MIN_PROTOCOL);
            assert!(PODMAN_INSTALL_MIN_PROTOCOL > APPS_MIN_PROTOCOL);
        }
        let cat = crate::verbs::catalog();
        for argv in [&["apps", "podman", "install"][..], &["apps", "podman", "uninstall"]] {
            let v = crate::verbs::Verb::parse(argv).expect("parses");
            assert!(cat.contains(&v), "{argv:?}");
            assert_eq!(v.class(), crate::verbs::Class::Daemon, "{argv:?}");
        }
    }

    #[test]
    fn semver_is_plain_xyz_and_orders_numerically() {
        assert_eq!(Semver::parse("0.45.10"), Some(Semver(0, 45, 10, 0)));
        assert!(Semver::parse("0.45.10") > Semver::parse("0.45.9"));
        for bad in [
            "",
            "1",
            "1.2",
            "1.2.3.4",
            "01.2.3",
            "1.2.x",
            "v1.2.3",
            "1.2.3-rc1",
            "1.2.3-rc.0",
            "1.2.3-rc.01",
            "1.2.3-rc.",
            "1.2.3-rc.1.2",
            "1.2.3-beta.1",
            "1.2.3-rc.1-rc.2",
            "1.2.3+rc.1",
            "1..3",
            "9999999.0.0",
        ] {
            assert!(Semver::parse(bad).is_none(), "{bad}");
        }
    }

    /// Release candidates (0.47.5): x.y.z-rc.N, below x.y.z, rc.N by N, and
    /// printed back as they were written (a marker, a trusted comment).
    #[test]
    fn semver_release_candidates_order_below_their_release() {
        let p = |s: &str| Semver::parse(s).unwrap_or_else(|| panic!("{s} parses"));
        assert_eq!(p("0.47.5-rc.1"), Semver(0, 47, 5, 1));
        assert!(p("0.47.5-rc.1").is_rc() && !p("0.47.5").is_rc());
        let order = ["0.47.4", "0.47.5-rc.1", "0.47.5-rc.2", "0.47.5-rc.10", "0.47.5", "0.47.6-rc.1", "0.48.0"];
        for w in order.windows(2) {
            assert!(p(w[0]) < p(w[1]), "{} < {}", w[0], w[1]);
        }
        for s in order {
            assert_eq!(p(s).to_string(), s);
        }
        let m = format_marker("0.47.5-rc.1", 7, "x86_64");
        let found = find_markers(m.as_bytes()).expect("an rc marker parses");
        assert_eq!(found[0].version, Semver(0, 47, 5, 1));
    }

    #[test]
    fn markers_round_trip_and_doctored_ones_fail() {
        let m = format_marker("0.45.5", 4, "x86_64");
        let mut bin = b"\x7fELF....".to_vec();
        bin.extend_from_slice(m.as_bytes());
        bin.extend_from_slice(b"\0trailing");
        let found = find_markers(&bin).unwrap();
        assert_eq!(
            found,
            vec![Marker {
                version: Semver(0, 45, 5, 0),
                protocol: 4,
                arch: "x86_64".into()
            }]
        );

        let mut two = bin.clone();
        two.extend_from_slice(format_marker("0.45.6", 4, "x86_64").as_bytes());
        assert_eq!(find_markers(&two).unwrap().len(), 2);

        assert!(find_markers(b"nothing here").unwrap().is_empty());
        for bad in [
            format!("{}0.45.5 proto=4 arch=riscv64;", marker_prefix()),
            format!("{}0.45.5 proto=4 arch=x86_64", marker_prefix()),
            format!("{}0.45 proto=4 arch=x86_64;", marker_prefix()),
            format!("{}0.45.5 proto=4 arch=x86_64 extra;", marker_prefix()),
            format!("{}0.45.5 proto= arch=x86_64;", marker_prefix()),
        ] {
            assert!(find_markers(bad.as_bytes()).is_err(), "{bad}");
        }
    }

    #[test]
    fn elf_machine_check() {
        let mut h = vec![0u8; 64];
        h[0..4].copy_from_slice(b"\x7fELF");
        h[4] = 2;
        h[5] = 1;
        h[18..20].copy_from_slice(&62u16.to_le_bytes());
        assert!(elf_matches(&h, "x86_64"));
        assert!(!elf_matches(&h, "aarch64"));
        h[18..20].copy_from_slice(&183u16.to_le_bytes());
        assert!(elf_matches(&h, "aarch64"));
        assert!(!elf_matches(&h[..63], "aarch64"));
        assert!(!elf_matches(b"#!/bin/sh\n", "x86_64"));
    }
}
