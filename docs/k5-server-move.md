# Moving a headless Linux server from K2 to K5

A K2 server (0.46.20 or newer, run by the systemd system unit
`k2-daemon.service` as its own user, data in that user's `~/.k2`) moves to K5
**in place**: the daemon, the `k5` program beside it and the root helper are
replaced; the home and everything in `~/.k2` stay where they are, and the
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

1. **K2 0.46.20 or newer, running and answering.** `k2 daemon status` as the
   daemon user. An older K2 is refused: update K2 first
   (`sudo sh install-daemon.sh --user k2 --version 0.46.20`).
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
            k2-root-helper-linux-$A k2-root-helper-linux-$A.sig k2-root-helper-linux-$A.sha256; do
       curl -fsSLO "$B/$f"
   done
   chmod 700 k5-cli-linux-$A
   ```

   The same files are on K5's GitHub release. The move reads only this folder
   and contacts no network, so an air-gapped server works the same once the
   folder is copied over.
4. **Look first.** Nothing is written:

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
   or newer, not a test build, its sha256. The bytes checked are the bytes
   installed.
2. **The server.** The unit is loaded, runs as a normal user (`User=`), from
   `<dir>/k2-daemon`, and is running; K2 at or above 0.46.20 answers its
   `/boot-status`; no user unit for the daemon competes with the system unit
   (a server run by a user unit is refused); `~/.k2` is a real folder and
   there is no `~/.k5`; nothing of K5 is there yet (a half-moved server is
   refused and pointed at its backup); the computer is a server by K5's rule.
   Each refusal names the fact that failed and ends with "Nothing was
   changed."
3. **The backup**, to `/var/backups/k2-to-k5/<UTC time>/` (`--backup-dir` to
   choose a place whose folders are all root's): `system/` (root only) holds
   the daemon and `k5` binaries, the unit file and its drop-ins, the root
   helper and `daemon.toml`; `move.json` (root only) says where each came
   from, with its sha256, and which versions moved; `db/` holds a sqlite
   `.backup` of every database under `~/.k2`, each checked with
   `PRAGMA integrity_check`. The daemon user finds, copies and checks the
   databases; the copies are then handed to root.
4. **The swap**, in this order: a drop-in
   `k2-daemon.service.d/k5-exit-77.conf` that adds
   `RestartPreventExitStatus=77` (only if the unit lacks it; K5's daemon
   exits 77 when it must wait for a person), a `systemctl daemon-reload`, the
   root helper (left alone when it is a package's link), the `k5` program,
   the daemon (the last two at the unit's ExecStart path). The unit file
   itself is not edited, and no user unit is written.
5. **Restart, never stop.** `systemctl restart k2-daemon.service`, then the
   move waits (`--wait`, 300 s by default) for `/boot-status` to say ready,
   K5, the release's version.
6. **The home was kept.** `keep-k2-home.json` is there, `~/.k2` is the same
   folder (device and inode) and no `~/.k5` exists.

The last lines name the backup and the exact command that goes back. A
failure after the first change starts with `THE MOVE DID NOT FINISH` and ends
with that command. Running the move again on a moved server says so and
exits 0.

## After: check

- `k2 daemon status` (or `k5 daemon status`) as the daemon user: K5, the
  release's version.
- The command line: look at `/usr/local/bin/k2` (`ls -l`, `head -3`) and run
  `k5 --version` as the daemon user. The move doesn't touch
  `/usr/local/bin/k2`; K5's daemon puts its own command in place when it
  starts. If `k5` isn't there yet, or `k2` still runs K2's script, note it
  and restart the unit once more before going on.
- `~/.local/state/dev.k5.app/keep-k2-home.json` exists, `~/.k2` is a folder
  (not a link), and there is no `~/.k5`.

## Going back

```sh
/root/k5-$V/k5-cli-linux-$A daemon install --back-to-k2 /var/backups/k2-to-k5/<time>
```

It works from any point a move stopped at. It checks every saved file
against `move.json` and that the unit still runs the recorded binary as the
recorded user, then puts back every saved file that differs, saying which:
the unit and its drop-ins, `daemon.toml`, the move's exit-77 drop-in removed
(then a reload), the root helper, the `k5` program, the daemon. It restarts,
waits for K2's version, and checks that every saved file is as the backup has
it. Run on a server that already matches the backup and runs K2, it says
"Nothing to do".

Nothing moved, so it is a binary swap: K2 0.46.20 ignores
`keep-k2-home.json` (it stays, so a later move finds the decision made) and
opens a database K5 changed (it logs the changes it doesn't know). The
database copies stay in `<backup>/db/` (root's); restoring them (daemon
stopped, then owned by the daemon user again) gives back the data as it was
before the move, without what K5 wrote since.

The alternative, without the backup: K2's `install-daemon.sh` with an
explicit downgrade, `sudo sh install-daemon.sh --user k2 --version 0.46.20
--no-service`, then `sudo systemctl restart k2-daemon.service`.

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
- **Root writes** the unit's drop-in folder, the root helper and the backup:
  only where every folder up to `/` is root's and writable by no one else,
  staged beside the target and renamed over it, never through a link. A
  daemon outside the home whose folders aren't all root's is written as the
  daemon user.
- **Programs**: the move runs `systemctl`, `getent` and `runuser` as root,
  and `cat`, `cp`, `chmod`, `mv`, `rm`, `find`, `head` and `sqlite3`
  (`-init /dev/null`) as the daemon user, each from
  `/usr/sbin:/usr/bin:/sbin:/bin` only, by its real path, which with every
  folder above it must be root's alone. Each runs with an empty environment
  except that `PATH` and `LC_ALL=C`, with arguments only (never a shell
  line), stdin from `/dev/null`, in a session of its own. Nothing in the
  daemon's ExecStart folder is ever run as root.
- **The unit**: the move adds the drop-in above, reloads and restarts. It
  never stops or disables the unit, never edits the unit file, and never
  writes a user unit.
