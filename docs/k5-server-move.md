# Moving a headless Linux server from K2 to K5

A K2 server (0.46.18 or newer, run by the systemd system unit
`k2-daemon.service` as its own user, data in that user's `~/.k2`) moves to K5
**in place**: the daemon, the `k5` program beside it and the root helper are
replaced, and `k5` and `k2` on PATH run K5's CLI; the home and everything in `~/.k2` stay where they are, and the
unit keeps its name and its user. K5's daemon recognises a server (no K2 or
K5 desktop app, no display, K2's server unit or no display manager) and
keeps `~/.k2` as its home. It records that once in
`~/.local/state/dev.k5.app/keep-k2-home.json` and never moves, links or
copies anything; no `~/.k5` is made.

The move is one command, run as root on the server with K5's own `k5`
program: `k5-cli-linux-<arch> daemon install --from-k2 <release folder>`.
Plain `daemon install` keeps refusing to replace another product's daemon,
and K2's `install-daemon.sh` keeps refusing K5 (it points here), so the swap
only happens when the server's owner asks for it.

A desktop doesn't use this: it moves with **Upgrade to K5** in the K2 app.

`k5 study server-move` is the same runbook, for agents.

In the commands below, `<version>` is the K5 release (0.47.0 or newer) and
`<arch>` is `x86_64` or `aarch64` (`uname -m`).

## Before

1. **K2 0.46.18 or newer, running and answering.** `k2 daemon status` as the
   daemon user. An older K2 is refused: update K2 first, in one of two ways
   (`k2 update` isn't one: it only shows the newest version and its page).

   - In the K2 app, connected to the server as its owner or an Admin:
     Settings, General, **Check for updates**, **Upgrade server**, then
     **Install & restart**.
   - On the server, with K2's own installer (the name after `--user` is the
     daemon's user, the unit's `User=`):

     ```sh
     sudo apt-get install -y minisign
     curl -fsSLO https://github.com/Alakazam-211/K2/releases/download/k2-feed/install-daemon.sh
     sudo sh install-daemon.sh --user "k2" --version 0.46.21 --no-service
     sudo systemctl restart k2-daemon.service
     ```

     It installs the last K2 (the daemon, its `k5` program and the root
     helper, each with its signature checked), never K5. Don't leave
     `--no-service` out: without it the installer writes a user unit beside
     the system unit. `--version` names the last K2.

   The floor is the server move's own, not the desktop's: a server keeps
   `~/.k2` in place, so the move needs nothing the last K2 added for the
   desktop switch.
   **Run by a system unit.** A K2 that `install-daemon.sh` set up under a
   systemd user unit (`~/.config/systemd/user/k2-daemon.service`) is refused,
   with nothing changed: moving a user unit isn't built yet. Keep that server
   on K2 for now; it keeps working, and K5 apps connect to it. The app's
   **Upgrade server** updates it too; so does `sh install-daemon.sh` (the same
   file as above, `--version 0.46.21` its only flag) run as the daemon's user.
2. **`sqlite3`.** `sudo apt-get install -y sqlite3`. Without it, back up
   `~/.k2` yourself and pass `--backup-done <path>`. (The signatures are
   checked inside the program; no `minisign` is needed.)
3. **K5's release files, in one folder only root can write.** The program
   runs as root, so it must sit where no one else can change it: under
   `/root`, never in a user's home or in the daemon's own folder (it refuses
   otherwise). As root:

   ```sh
   sudo -i
   V=<version>; A=<arch>; B=https://dl.k5.dev/k5/releases/download/v$V
   mkdir -m 700 /root/k5-$V && cd /root/k5-$V
   for f in daemon-latest.json \
            k2-daemon-linux-$A k2-daemon-linux-$A.sig2 \
            k5-cli-linux-$A k5-cli-linux-$A.sig2 k5-cli-linux-$A.sha256 \
            k2-root-helper-linux-$A k2-root-helper-linux-$A.sig k2-root-helper-linux-$A.sha256 \
            k2-app-engine-linux-$A k2-app-engine-linux-$A.sig; do
       curl -fsSLO "$B/$f"
   done
   chmod 700 k5-cli-linux-$A
   ```

   Run it from any folder; a relative path is taken from the folder you are
   in. Run this folder's own `k5-cli-linux-<arch>`: the `k5` command the move
   installs is the CLI that program carries, and it must be the release's
   version (another is refused).

   The last two are the App engine, for a server that runs Apps in
   containers. They are optional: without them the move says so, K5 downloads
   the engine after its first start, and Apps keep running on the current one
   until then. One without the other is refused: the signature can come up to
   an hour after the release, so fetch it again, or delete the engine's file.

   The same files are on K5's GitHub release. The move reads only this folder
   and contacts no network, so an air-gapped server works the same once the
   whole folder is copied over, the App engine with it. (Left out there, K5
   can't download it: `k5 app engine install --from <folder>` installs it
   later from a folder with the two files.)
4. **Free disk space.** The server keeps running on the disk the move writes
   to, so the move adds up what it needs before it writes anything: the copies
   of K2's programs and of every database (with its write-ahead log), K5's
   programs beside K2's until the restart, a passing copy of them in `/tmp`,
   K5's first start, and 256 MB that stay free. On each disk it compares that
   with what is free, and refuses with both numbers and what to free. Count on
   about 1 GB plus twice the size of the databases. `--backup-dir` puts the
   backup on another disk.
5. **Look first.** Nothing is written:

   ```sh
   /root/k5-$V/k5-cli-linux-$A daemon install --from-k2 /root/k5-$V --dry-run
   ```

## The move

```sh
/root/k5-$V/k5-cli-linux-$A daemon install --from-k2 /root/k5-$V
```

In order, with nothing changed until every check passes:

1. **The files.** The daemon and the `k5` program: signed by a K5 update key
   for exactly that file and version, their sha256 (the daemon's from
   `daemon-latest.json`, the program's from its `.sha256`), and K5's brand
   mark in both. The root helper: signed by a root-helper key, its build
   marker equal to the signed comment and the release's version, protocol 3
   or newer, not a test build, its sha256. The App engine, when the folder
   holds it: signed by a root-helper key, its build marker equal to the signed
   comment and the release's version, and K5's brand mark. The bytes checked
   are the bytes installed.
2. **The server.** The unit is loaded, runs as a normal user (`User=`), from
   `<dir>/k2-daemon`, and is running; K2 at or above 0.46.18 answers its
   `/boot-status`; no user unit for the daemon competes with the system unit:
   one that is enabled (an entry in a `*.wants` folder of the user's units)
   or running refuses the move, a stale file that is neither is left where
   it is, said, and recorded in `move.json` (`ignoredUserUnits`) (a server
   run by a user unit is refused, with the next step);
   `/usr/local/bin` and every folder above it are root's alone, and
   `/usr/local/bin/k5` is nothing, a copy of the CLI or a link to the `k5`
   program; `~/.k2` is a real folder and
   there is no `~/.k5`; nothing of K5 is there yet (a half-moved server is
   refused and pointed at its backup); the computer is a server by K5's rule;
   each disk the move writes to has room (`--dry-run` makes the same check).
   Each refusal names the fact that failed and ends with "Nothing was
   changed."
3. **The backup**, to `/var/backups/k2-to-k5/<UTC time>/` (`--backup-dir` to
   choose a place whose folders are all root's): `system/` (root only) holds
   the daemon and `k5` binaries, the unit file and its drop-ins, the root
   helper, `daemon.toml` and each command the move changes (`cmd-<n>`);
   `move.json` (root only) says where each came
   from, with its sha256, and which versions moved; `db/` holds a copy of
   every database under `~/.k2` (four folders deep; a `/` in its path is a `%`
   in the copy's name): of the sqlite ones (`*.db`, `*.sqlite`, `*.sqlite3`:
   `k2.db`, `vault/vault.db` and the others) a sqlite `.backup`, checked with
   `PRAGMA integrity_check`; of the redb ones (`*.redb`: Threads in
   `k2-threads.redb`, live documents in `docs.redb`) a copy taken while K2
   runs, kept only when every page's checksum in it matches; `tunnel/` holds
   `~/.k2/tunnel-cert.pem` and `~/.k2/tunnel-key.pem` as they were (the
   server's certificate for its name under K2's zone). The daemon user finds
   and reads the databases; the copies are root's. If any of it fails, the
   move deletes the folder it made (nothing else), says so, and says whether
   K2 still answers; nothing on the server has changed. It also stops when
   something else has taken the disk's space meanwhile, before the disk is
   full.
4. **The swap**, in this order: a drop-in
   `k2-daemon.service.d/k5-exit-77.conf` that adds
   `RestartPreventExitStatus=77` (only if the unit lacks it; K5's daemon
   exits 77 when it must wait for a person), a `systemctl daemon-reload`, the
   root helper (left alone when it is a package's link), the `k5` command,
   the App engine (below), the `k5` program and the daemon (both at the unit's
   ExecStart path), the restart (5), and once K5 answers the `k2` links. A cut
   after any step leaves a server that works: `k2` is K2's until K5 is what
   runs, and K2's `k2` works with K5's daemon too. The commands:
   - `/usr/local/bin/k5`: K5's CLI, `0755`, written under a fresh name with
     its owner and mode set before it is renamed into place. Root's whenever
     a root helper is installed (its cli-refresh keeps a root-owned command
     current and tends the `k2` link, and the daemon user can't write what
     root runs); with no root helper, owned as K2's `/usr/local/bin/k2` was
     (the daemon user's on a provisioned server, so K5's daemon keeps it
     current at each start, as K2's did);
   - `/usr/local/bin/k2`: a link to `k5` (another program or link named `k2`
     there is left as it is, and the move says so);
   - `~/.local/bin/k2` or `~/.local/bin/k5`, when one is a copy of the CLI the
     daemon user owns (K2's daemon puts one there when it can't write
     `/usr/local/bin`; another owner's copy is left, and said): a
     link to `/usr/local/bin/k5`, written as the daemon user, so a login
     shell (which puts `~/.local/bin` first) runs K5's CLI too.

   Then the App engine, when the release folder holds it and one is installed
   here: into `~/.k2/update/engine/<version>/`, as the daemon user. K5 installs
   it from there in the minutes after its first start, through the root helper,
   which checks the signature again (`k5 app engine status`); Apps run on the
   current engine until then.

   The unit file itself is not edited, and no user unit is written.
5. **Restart, never stop.** First each skin gateway is stopped (`k2-daemon
   --skin-gateway ... --app <id>`, a published `--skin` site's helper: it
   runs detached and outlives restarts and updates, so without this K5 would
   re-adopt K2's old one, a deleted binary): its process group, as the
   daemon user; `move.json` (`skinGateways`) records each one's argv. Then
   `systemctl restart k2-daemon.service`, and the move waits (`--wait`, 300 s
   by default) for `/boot-status` to say ready, K5, the release's version,
   and checks that each gateway runs again from the daemon now at ExecStart
   (K5 starts it from its `published_services` row). The site's guests sign
   in again. The gateways stopped are scanned right before the stop, and
   each pid is checked again (its argv and binary) just before each signal.
   `--back-to-k2` does the same the other way, for the gateways running
   right before it: an App `move.json` records that was stopped or removed
   on K5 since is said, not waited for.
6. **The home was kept.** `keep-k2-home.json` is there, `~/.k2` is the same
   folder (device and inode) and no `~/.k5` exists.

**If the move is cut off** (a power cut, a kill), no file is half-written:
each is the old one or the new one, whole, and each step is written down as it
finishes (`/var/backups/k2-to-k5/.progress.json`). Run the same command again:

- K2's daemon is still the one in place: the move says what is K5's already
  and the command that goes back. Run that, then move again, so the new backup
  is as of the move.
- K5's daemon is in place (the server may have started on it meanwhile): the
  move says what isn't done yet and does it (the commands, the restart, its
  own checks), with the backup it already has. Use the same release folder.
- The move had finished: it says so and exits 0.

A closed terminal or a dropped ssh connection doesn't stop the move. Ctrl-C
during the backup stops it, and the backup is deleted; after that the move
goes on to the restart, and Ctrl-C only ends the wait for K5.

The last lines name the backup and the exact command that goes back. A
failure after the first change starts with `THE MOVE DID NOT FINISH`, says
whose each part of the server is now (K2's or K5's), what is running and what
a restart of the computer would start, and ends with that command.

## After: check

- `k2 daemon status` (or `k5 daemon status`) as the daemon user: K5, the
  release's version.
- The command line: `ls -l /usr/local/bin/k2` is a link to `k5`, and
  `k2 --version` and `k5 --version` as the daemon user (a login shell) say
  the release's version.
- `~/.local/state/dev.k5.app/keep-k2-home.json` exists, `~/.k2` is a folder
  (not a link), and there is no `~/.k5`.

## Sew, and published sites

- The move doesn't upgrade Sew (chat and calls): it keeps running as it is.
  A call through the server's address is cut once, at the restart.
- Upgrade Sew on K5 only when you are sure the server stays on K5. If you
  upgraded it and want to go back to K2, roll Sew back on K5 first:
  k5 hostchat rollback --accept-data-loss
  The owner confirms with their password. Chat written since the upgrade
  leaves the live chat and stays in a kept backup.
- If you went back to K2 with the newer Sew, chat and calls keep running, but
  K2 can't restart or manage them. Moving to K5 again fixes that.
- If a move was cut off and a site published from the server doesn't answer
  afterwards, run the same move command again. A move was cut off when its
  output stops before "Moved:", the daemon's status still shows K2's version,
  and /var/backups/k2-to-k5/.progress.json ends with "done":false

## Going back

```sh
/root/k5-$V/k5-cli-linux-$A daemon install --back-to-k2 /var/backups/k2-to-k5/<time>
```

It works from any point a move stopped at, and from any point an earlier move
back stopped at. It needs free disk space too: K2's programs beside K5's until
the restart, and a passing copy of them in `/tmp` (about 500 MB). Short of it,
it changes nothing and says both numbers, what to free (never the backup it
goes back with), and the command to run again. If it stops partway
(`THE MOVE BACK DID NOT FINISH`), it says whose each part of the server is
now, what is running, what a restart would start, and the command to run: the
same one, which goes on from there.

It checks every saved file
against `move.json` and that the unit still runs the recorded binary as the
recorded user, then puts back every saved file that differs, saying which:
the unit and its drop-ins, `daemon.toml`, the move's exit-77 drop-in removed
(then a reload), the root helper (when the one going back is from before the
kernel checks for agents, the installed helper's
`badge-unload` runs first, as root; after a later move the checks stay off
until the owner turns them on), the `k5` program, the daemon, and the
commands (`/usr/local/bin/k2` and `~/.local/bin/k2` as they were, with their
owner and mode; `/usr/local/bin/k5` removed when there was none). It restarts,
waits for K2's version, and checks that every saved file is as the backup has
it. `k2` goes back before `k5` is taken away, so there is a working `k2` at
every moment. Run on a server that already matches the backup and runs K2, it says
"Nothing to do".

Nothing moved, so it is a binary swap: K2 ignores `keep-k2-home.json` (it
stays, so a later move finds the decision made) and runs on a database K5
changed. K5's migrations add tables, nullable or defaulted columns,
indexes, triggers on its own new tables and a seed row; they remove or
rename nothing an older K2 reads, and K2's migration runner skips names it
doesn't know (newer K2s also log them).
A command the move changed (`/usr/local/bin/k2`, `/usr/local/bin/k5`,
`~/.local/bin/k2`) that someone changed again after the move is left as it
is, and the move back says so. K5 turns on the new `k5` command in
K2's kept settings (`~/.k2`), and it stays on after going back: K2 may then
link `~/.local/bin/k2` to its own `k5-cli`. `k2` still works and reports
K2's version.
K5's daemon may have made `~/.local/bin/k5` as well: it stays, and runs the CLI
that is in place. The App engine goes back the way it came: K2's daemon installs its own
version's at its next start, downloading it when it isn't staged; Apps run on
the engine that is there until then. An air-gapped server needs K2's
`k2-app-engine` and its `.sig` in a folder for `k2 app engine install --from`.
The database copies stay in `<backup>/db/` (root's). The rest of `~/.k2` (the
vault's key, settings, `docs-blobs/`) is not copied, and neither is what lives
outside it (Apps' data, hosted mail, Postgres, voice and chat): the move
changes none of it.

### Putting the databases back as they were before the move

Going back doesn't need this: K2 runs on the databases as they are. Do it only
to undo what was written since the move, and only after going back to K2.

- **Everything written since the move is lost**: messages and Threads,
  reminders, tickets, people and sign-ins, vault secrets, on K5 and on K2
  since. It ends the agents' and terminals' sessions (the daemon is stopped).
- **All the copies go back together.** Threads' lines are in
  `k2-threads.redb` and their numbering in `k2.db`. The move copies the lines
  first and the numbering after them, so a number is never given twice (a post
  made in between leaves a gap), and notes that in `move.json`. The script
  refuses a backup without that note, or with either copy missing.
- **Agents get no secret files afterwards** until the owner confirms the vault
  in **Settings → Vault** (it sees that it is older than it was).

A copy's name holds its path with `%` for `/` (`vault%vault.db` is
`~/.k2/vault/vault.db`). The files that are there, with their `-wal` and `-shm`
files (sqlite applies a leftover one to the copy, which brings the newer data
back), are moved to `k2-before-restore-<time>/` in the daemon user's home,
never deleted. Save this as `/root/restore-k2-db.sh` and run, as root, over ssh
(not in a K2 terminal: that ends with the daemon),
`sh /root/restore-k2-db.sh /var/backups/k2-to-k5/<time>` (and the unit's name
after it when it isn't `k2-daemon.service`). It checks everything it can before
it stops the daemon, and starts the daemon again only when every sqlite copy
says `ok`:

```sh
# restore-k2-db.sh <backup folder> [<unit>]
set -eu
umask 077
no() { echo "$1: nothing was changed"; exit 1; }
[ "$(id -u)" -eq 0 ] || no "Run this as root"
[ -n "${1:-}" ] || no "Give the backup folder"
B="$(cd "$1" && pwd -P)" || no "$1 isn't a folder"
UNIT="${2:-k2-daemon.service}"
cd /
command -v sqlite3 >/dev/null || no "sqlite3 isn't installed"
[ -f "$B/move.json" ] || no "$B has no move.json"
U="$(systemctl show "$UNIT" -p User --value)"
pw="$(getent passwd "${U:-?}")" || no "$UNIT runs as no user of this computer"
grep -qF "\"unit\":\"$UNIT\",\"user\":\"$U\"" "$B/move.json" || no "$B isn't a backup of $UNIT run by $U"
grep -qF '"databaseOrder":"redb-before-sqlite"' "$B/move.json" || no "$B doesn't say in which order its copies were made"
home="$(printf '%s\n' "$pw" | cut -d: -f6)"
H="$home/.k2"; A="$home/k2-before-restore-$(date +%s)"
[ -n "$home" ] && [ -d "$H" ] && [ ! -L "$H" ] && [ -f "$H/k2.db" ] || no "There is no K2 home at $H"
bin="$(sed -n 's/.*"exec":"\([^"]*\)".*/\1/p' "$B/move.json")"
as() { runuser -u "$U" -- "$@"; }
as test -f "$bin" && as test -r "$bin" || no "There is no daemon at $bin that $U can read"
m=K5_BRAND_MARK; found=0
as grep -aqF "$m=k5" "$bin" || found=$?
[ "$found" != 0 ] || no "K5 is what runs here, go back to K2 first"
[ "$found" = 1 ] || no "Can't tell whose daemon $bin is"
[ -f "$B/db/k2.db" ] && [ -f "$B/db/k2-threads.redb" ] || no "$B has no copy of both k2.db and k2-threads.redb"
for c in "$B"/db/*; do
    [ -f "$c" ] && [ ! -L "$c" ] || no "$c isn't a plain file"
    case "$c" in *..*) no "$c has .. in its name" ;; esac
done
[ ! -e "$A" ] && [ ! -L "$A" ] || no "$A is there already"
systemctl stop "$UNIT"
trap 'echo "Stopped partway. $UNIT is left stopped; what was there before is in $A. Put right what failed and run this again."' EXIT
as mkdir -m 700 "$A"
for c in "$B"/db/*; do
    n="$(basename "$c" | tr % /)"; d="$(dirname "$n")"
    as mkdir -p "$A/$d" "$H/$d"
    for s in "" -wal -shm -journal; do
        if [ -e "$H/$n$s" ] || [ -L "$H/$n$s" ]; then as mv "$H/$n$s" "$A/$n$s"; fi
    done
    as sh -c 'umask 077; cat >"$1"' sh "$H/$n" <"$c"
    case "$n" in *.redb) continue ;; esac
    r="$(as sqlite3 -init /dev/null "$H/$n" 'PRAGMA integrity_check')" || r="sqlite3 failed"
    echo "$n: $r"
    [ "$r" = ok ] || exit 1
done
systemctl start "$UNIT"
trap - EXIT
echo "Done. What was there before is in $A"
```

If it stops partway, run it again: each run starts from the backup, and each
keeps what it found in a folder of its own.

The alternative, without the backup: K2's `install-daemon.sh` with an
explicit downgrade to the K2 the server ran (`move.json`'s `k2Version`),
`sudo sh install-daemon.sh --user k2 --version <that version> --no-service`,
then `sudo systemctl restart k2-daemon.service`, and put `/usr/local/bin/k2`
back from `system/cmd-<n>`.

## Exit codes

`0` done or already done; `1` refused or failed (the lines say why and,
after a change, how to go back); `2` usage.

## Who reads, writes and runs what

- **Under the daemon user's home**, every write goes through
  `runuser -u <user> --` (the daemon and `k5` program at a `~/.local/bin`
  ExecStart), and so do the reads of those binaries and of `~/.k2`'s
  databases. Root itself reads one file there, `~/.k2/daemon.port`, one path
  component at a time without following a link, and only a regular file; and
  it looks at file names and types (`~/.k2`, `~/.k5`, the decision file).
- **Root writes** the unit's drop-in folder, the root helper, the backup and
  `/usr/local/bin/k5` and `/usr/local/bin/k2`:
  only where every folder up to `/` is root's and writable by no one else,
  staged beside the target and renamed over it, never through a link. A
  daemon outside the home whose folders aren't all root's is written as the
  daemon user.
- **Programs**: the move runs `systemctl`, `getent` and `runuser` as root,
  and `cat`, `cp`, `chmod`, `mv`, `ln`, `rm`, `mkdir`, `sync`, `find`,
  `head`, `timeout`, `kill` and `sqlite3` (`-init /dev/null`) as the daemon
  user, each from `/usr/sbin:/usr/bin:/sbin:/bin` only, by its real path,
  which with every folder above it must be root's alone. Each runs with an empty environment
  except that `PATH` and `LC_ALL=C`, with arguments only (never a shell
  line), stdin from `/dev/null`, in a session of its own, in the folder `/`.
  Nothing in the daemon's ExecStart folder is ever run as root.
- **The unit**: the move adds the drop-in above, reloads and restarts. It
  never stops or disables the unit, never edits the unit file, and never
  writes a user unit.
