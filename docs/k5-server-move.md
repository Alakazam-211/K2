# Moving a headless Linux server from K2 to K5

A K2 server (0.46.20 or newer, run by the systemd system unit
`k2-daemon.service` as its own user, data in that user's `~/.k2`) moves to K5
**in place**: the daemon, the `k5` program beside it and the root helper are
replaced; the home, the unit and everything in `~/.k2` stay where they are.
K5's daemon recognises a server (no K2 or K5 desktop app, no display, K2's
server unit or no display manager) and keeps `~/.k2` as its home. It records
that once in `~/.local/state/dev.k5.app/keep-k2-home.json` and never moves,
links or copies anything; no `~/.k5` is made.

The move is one command, run as root on the server with K5's own `k5`
program: `k5 daemon install --from-k2 <release folder>`. Plain
`k5 daemon install` keeps refusing to replace another product's daemon, and
K2's `install-daemon.sh` keeps refusing K5 (it points here), so the swap only
happens when the server's owner asks for it.

A desktop doesn't use this: it moves with **Upgrade to K5** in the K2 app.

`k5 study server-move` is the same runbook, for agents.

## Before

1. **K2 0.46.20 or newer, running and answering.** `k2 daemon status` as the
   daemon user. An older K2 is refused: update K2 first
   (`sudo sh install-daemon.sh --user k2 --version 0.46.20`).
2. **`minisign` and `sqlite3`.** `sudo apt-get install -y minisign sqlite3`.
   Without `sqlite3`, back up `~/.k2` yourself and pass `--backup-done <path>`.
3. **K5's release files, in one folder.** For the server's arch (`uname -m`:
   `x86_64` or `aarch64`), from one K5 release (0.47.0 or newer):

   ```sh
   V=0.47.3; A=x86_64; B=https://dl.k5.dev/k5/releases/download/v$V
   mkdir -p ~/k5-$V && cd ~/k5-$V
   for f in daemon-latest.json \
            k2-daemon-linux-$A k2-daemon-linux-$A.sig2 \
            k5-cli-linux-$A k5-cli-linux-$A.sig2 k5-cli-linux-$A.sha256 \
            k2-root-helper-linux-$A k2-root-helper-linux-$A.sig k2-root-helper-linux-$A.sha256; do
       curl -fsSLO "$B/$f"
   done
   chmod +x k5-cli-linux-$A
   ```

   The same files are on K5's GitHub release. The move reads only this folder
   and contacts no network, so an air-gapped server works the same once the
   folder is copied over.
4. **Look first.** Nothing is written:

   ```sh
   sudo ./k5-cli-linux-$A daemon install --from-k2 ~/k5-$V --dry-run
   ```

## The move

```sh
sudo ./k5-cli-linux-$A daemon install --from-k2 ~/k5-$V
```

In order, with nothing changed until every check passes:

1. **The files.** The daemon and the `k5` program: signed by a K5 update key
   for exactly that file and version (minisign, prehashed), their sha256 (the
   daemon's from `daemon-latest.json`, the program's from its `.sha256`), and
   K5's brand mark in both. The root helper: signed by a root-helper key, its
   build marker equal to the signed comment and the release's version, its
   sha256.
2. **The server.** The unit is loaded, runs as a normal user (`User=`), from
   `<dir>/k2-daemon`, and is running; K2 at or above 0.46.20 answers its
   `/boot-status`; no user unit for the daemon competes with the system unit;
   `~/.k2` is a real folder and there is no `~/.k5`; the computer is a server
   by K5's rule. Each refusal names the fact that failed and ends with
   "Nothing was changed."
3. **The backup**, to `/var/backups/k2-to-k5/<UTC time>/` (`--backup-dir` to
   choose): `system/` (root only) holds the daemon and `k5` binaries, the unit
   file and its drop-ins, the root helper and `daemon.toml`; `move.json` (root
   only) says where each came from, with its sha256, and which versions moved;
   `db/` (the daemon user's) holds a sqlite `.backup` of every database under
   `~/.k2`, each checked with `PRAGMA integrity_check`. The databases are read
   and copied as the daemon user, never as root.
4. **The swap.** If the unit lacks `RestartPreventExitStatus=77` (K5's daemon
   exits 77 when it must wait for a person), a drop-in
   `k2-daemon.service.d/k5-exit-77.conf` adds it. The root helper is replaced
   (left alone when it is a package's link). The `k5` program and the daemon
   are replaced at the unit's ExecStart path, as the daemon user when it owns
   them. The unit keeps its name and `User=`; no user unit is written.
5. **Restart, never stop.** `systemctl restart k2-daemon.service`, then the
   move waits (`--wait`, 300 s by default) for `/boot-status` to say ready,
   K5, the release's version.
6. **The home was kept.** `keep-k2-home.json` is there, `~/.k2` is the same
   folder (device and inode) and no `~/.k5` exists.

The last lines name the backup and the exact command that goes back. A
failure after the first change starts with `THE MOVE DID NOT FINISH` and ends
with that command. Running the move again on a moved server says so and
exits 0.

## Going back

```sh
sudo ./k5-cli-linux-$A daemon install --back-to-k2 /var/backups/k2-to-k5/<time>
```

It checks every saved file against `move.json`, checks the unit still runs
the recorded binary as the recorded user and that the binary there is K5's,
and refuses a database that K5 gave a floor migration (K2 refuses those; none
exists as of 0.47.3). Then it puts back the unit and drop-ins (only where they
differ), removes the exit-77 drop-in if the move added it, restores the root
helper, the `k5` program and the daemon, restarts, and waits for K2's
version. Nothing moved, so it is a binary swap: K2 0.46.20 ignores
`keep-k2-home.json` (it stays, so a later move finds the decision made), and
K5's database migrations are additive, so K2 runs on the database as K5 left
it (it logs the migrations it doesn't know). The database copies stay in
`<backup>/db/`; restoring them (daemon stopped, as the daemon user) gives back
the data as it was before the move, without what K5 wrote since.

The alternative, without the backup: K2's `install-daemon.sh` with an
explicit downgrade, `sudo sh install-daemon.sh --user k2 --version 0.46.20
--no-service`, then `sudo systemctl restart k2-daemon.service`.

## Exit codes

`0` done or already done; `1` refused or failed (the lines say why and, after
a change, how to go back); `2` usage.

## Who reads and writes what

- Root writes only root's places: the unit's drop-in folder, the root helper
  (staged beside it, renamed over it, never through a link) and the backup.
- Everything under the daemon user's home (a `~/.local/bin` ExecStart, the
  `k5` program, the databases) is read and written through
  `runuser -u <user> --`, never by root.
- The move restarts the unit; it never stops, disables or edits it, and never
  writes a user unit.
