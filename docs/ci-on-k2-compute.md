# CI and release builds on K2 Compute

K2 runs its own CI and its Linux release builds on its compute nodes
instead of paid GitHub runners. GitHub stores the files and shows a
commit status. The GitHub workflows stay as the fallback.

## One Rust version

`rust-toolchain.toml` pins the compiler for every machine that builds K2:
the Macs, the mac-q release, the Linux nodes, the Windows box and
GitHub. rustup reads the file; Homebrew's cargo does not, so a build Mac
needs rustup. `release.sh` Step 0.4 installs the pinned toolchain if it's
missing and stops if `rustc -V` names another version
(`K2_SKIP_RUST_PIN_CHECK=1` skips the check, loudly).

On a compute node an explicit `--needs rust@X` sets `RUSTUP_TOOLCHAIN`,
which **overrides** the checkout's `rust-toolchain.toml`. So for K2's own
repo, send the pinned version, never `rust@stable`:

```
k2 compute run <node> --sha <sha> --needs rust@1.99.1,cmake@3 … -- …
```

1.99.1 is today's pin: read it from `rust-toolchain.toml` at the commit
you send, or in a script `$(k2_rust_need <sha>)` from
`scripts/lib/rust-pin.sh`.

The scripts read the pin at the commit they send (`scripts/lib/rust-pin.sh`:
`k2_rust_pin`, `k2_rust_need`). `tests/packaging/rust-pin.sh` fails when
the file, the workflows' `toolchain:` lines or a script disagree.

**The Mac nodes** (rig1-mac, rig2-mac, rig3-mac) list rustc 1.99.0 in
`k2 compute nodes`: that is the node's default toolchain, not what a K2
job gets. A job that sends `--needs rust@1.99.1`, or sends no rust need at
all (the checkout's `rust-toolchain.toml` then applies), gets 1.99.1: the
node's own rustup installs it on first use, and its `cargo/bin` comes
before Homebrew's on the job's PATH (checked 2026-11-05, jobs 23653d45 on
rig1-mac and fa715dba on rig2-mac: `rustc 1.99.1`). No exception is needed.
The same holds for the Linux nodes.

To move to a new Rust: change `channel` in `rust-toolchain.toml` and the
four `toolchain:` lines in `.github/workflows`, then run the full gate on
a node.

## The CI gate

```
push to main / integ/*
  └─ mac-q: k2 job k2-ci-poll (cron every 2 min, workspace k2-ci)
       scripts/ci/k2-ci-poll.sh --once            (never waits for a job)
         1. reap: run-checks.sh --reap <sha> for every run in flight
              all jobs ended → final statuses; past the deadline → error
         2. submit: the first tip not seen yet (main first), while fewer
            than K2_CI_MAX_INFLIGHT (2) runs are in flight:
              run-checks.sh <sha> --submit-only --ref <branch>
                k2 compute run --any --os linux --arch x86_64 --tier ci \
                  --sha <sha> --needs rust@<pin at sha>,… --mem 24G \
                  --supersede k2-ci/<branch>/<part> -- scripts/ci/checks.sh <part>
                for each part: web, rust-check, rust-test, audit
       scripts/ci/post-status.sh → POST /repos/Alakazam-211/K2/statuses/<sha>
           context k2-compute/<part>
           pending → success | failure (checks failed) | error (infra)
```

- **`scripts/ci/checks.sh <part>`** holds `checks.yml`'s steps.
  `tests/packaging/ci-gate.sh` fails when a `run:` command in
  `checks.yml` is missing from `checks.sh`. `checks.yml` itself runs only
  by hand (`workflow_dispatch`, since 2026-11-05): GitHub's runners no
  longer check pushes or PRs, and these `k2-compute/*` statuses are the
  check.
- **The parts:** `web` (packaging tests, bun, typecheck, vitest, the SDK,
  the hosted build), `rust-check` (`cargo check -D warnings`, all
  targets, plus the airgap feature), `rust-test` (the nextest subsets) and
  `audit` (`cargo audit` and osv-scanner over `Cargo.lock` and `bun.lock`,
  pinned tools, a canary that proves the scanners still catch a known
  advisory). Rust parts ask the node for `cargo-nextest`, `cmake@3`,
  `node@22` (some Rust tests run node), `pkg-config`, `zlib1g-dev`,
  `libssl-dev` and `libasound2-dev` (the native-voice crates link ALSA).
- **Allowed advisories:** each one is listed in `osv-scanner.toml` with a
  reason and a review-by date at most 90 days out, and by ID in
  `.cargo/audit.toml`; `scripts/ci/audit-ignores.py` fails the part on an
  expired or unexplained entry. Warnings (yanked versions) still print
  and don't fail. Example: RUSTSEC-2026-0441, `pin-utils` unmaintained,
  reached only through `portable-pty 0.8 -> nix 0.25`; allowed until
  2027-01-15, fixed by moving to portable-pty 0.9.
- **`--tier ci`** puts each job first in the node's queue. No slots are
  reserved for CI. The workspace's grants need `--ci` (only the owner or
  an Admin can give that).
- **Where jobs run:** no node is named, so K2 picks one of the Linux
  nodes the submitting workspace is granted. For the poller that is
  `k2-ci`, and its grants are the fence: rig7-vps, rig8-vps, rig9-vps and
  rig10-vps. rig12-vps (the fuzz node) never takes CI: `k2-ci` has no
  grant there, so even naming it is refused (`not_granted`). arch-box is
  an Arch node, so the Debian `sys:` packages fail there: don't grant it
  to `k2-ci`. If the submitting workspace is granted it anyway, the
  scripts add `--avoid arch-box` (K2 0.46.8+; `K2_COMPUTE_AVOID` changes
  the list). To pin a part
  to a node, set `K2_CI_NODE_WEB`, `K2_CI_NODE_RUST_CHECK`,
  `K2_CI_NODE_RUST_TEST` or `K2_CI_NODE_AUDIT` to its name.
- **A newer push replaces an older one.** If a branch moves before its
  older jobs start, those queued jobs are cancelled and the older commit
  gets `error` "superseded by a newer push". A job that is already
  running is never stopped.
- **Statuses carry no link.** The description names the job and the
  node. The logs stay in K2: `k2 compute logs <job> --failures`.
- **By hand:** `scripts/ci/run-checks.sh <full 40-character sha> [--parts rust-test] [--rust-test-shards N]`
  submits, waits and posts, for any commit, pushed or not.
  - `--rust-test-shards N` (or `K2_CI_RUST_TEST_SHARDS=N`, 2..16) splits
    `rust-test` across `N` parallel compute jobs via
    `scripts/ci/checks.sh rust-test --shard I/N` (`--partition count:I/N`)
    and aggregates their verdicts into one `k2-compute/rust-test` status
    with every shard job id kept in the run record.
  - Inside `checks.sh rust-test`, the 22 serial `cargo nextest` calls are
    consolidated into 6 grouped runs by feature set and target boundary,
    and the hermetic shell tests run in parallel. Inside `checks.sh audit`,
    `cargo-audit`, `osv-scanner` and `cargo-deny` run in parallel, and
    `scripts/ci/cargo-deny.sh` checks shipped crates and `SIDE` lockfiles
    in parallel (`CARGO_DENY_JOBS`).
  - It runs as the workspace you call it from (a K2 terminal of that
    workspace, or `K2_CI_WORKSPACE=<name>`), on that workspace's granted
    nodes.
  - It posts real statuses under the same `k2-compute/*` names as the
    poller. `K2_CI_DRY_RUN=1` prints them instead. Without a token the
    checks still run, and each status says "not posted".
  - From a workspace whose grants lack `--ci`, add `K2_CI_TIER=standard`.
  - A K2 CLI older than 0.46.5 has no `--tier`; the scripts then send
    `--gate`, which is the same CI tier.
- **Not a heartbeat, not a git hook:** a heartbeat wakes an LLM and costs
  tokens, and a git hook misses pushes made from other machines.
- **Tests run under cargo-nextest**, profile `ci` in
  `.config/nextest.toml`: each test in its own process, no retries,
  failures at the end of the log, JUnit for
  `k2 compute logs --failures`.
- **Whole suites, split:** `scripts/test-on-nodes.sh [--crate C]...` runs
  `k2 compute test --shards 3 --profile ci --os linux` per crate.

State lives in `~/.local/state/k2-ci/`:
- `seen.tsv`;
- `inflight/<sha>.tsv` (a run whose jobs haven't all ended);
- `runs/<sha>.json`;
- `logs/<sha>.log`.

Nothing goes in `~/.k2`.

### The statuses token

The token is a fine-grained PAT with only *Commit statuses: write* on
Alakazam-211/K2. Never use the owner's `gh` login. `post-status.sh` looks
for it in this order:

1. `CI_STATUSES_TOKEN`: the job's vault grant. A vault env grant can't
   use a `K2_*` name (`env_name_not_allowed`), so grant it like this:
   `k2 vault grant K2_CI_STATUSES_TOKEN --to job:k2-ci-poll --as env --env-name CI_STATUSES_TOKEN`
2. `K2_CI_STATUSES_TOKEN`, set by hand for a run outside the job.
3. The macOS login keychain item `k2-ci-statuses` (account `github`).

The token reaches curl on stdin, never in argv. To put the PAT into the
vault in the first place, the owner fills a secret card
(`k2 thread secret <addr> --name K2_CI_STATUSES_TOKEN --for api.github.com`);
the value never passes through a chat or a file.

### Setting it up on mac-q (owner steps)

1. **A CI checkout** (not the release checkout):
   `git clone git@github.com:Alakazam-211/K2.git ~/k2-ci/K2`, then add it
   as workspace `k2-ci`:
   `k2 agent hire ~/k2-ci/K2 --name k2-ci --mode off --no-wiki --no-agents-md`
2. **Grants**, exactly these four nodes:
   `k2 compute grant <node> --workspace k2-ci --ci --max-time 2h --max-parallel 2 --max-queued 20`
   for rig7-vps, rig8-vps, rig9-vps and rig10-vps. mac-q's K2 must be a
   server on each of them: `k2 compute nodes` there lists the nodes it
   can use.
3. **Seed, then try it.** `--dry-run` really runs the jobs; it only
   prints the statuses instead of posting them. From `~/k2-ci/K2`, in a
   K2 terminal of `k2-ci`:
   - run `scripts/ci/k2-ci-poll.sh --mark-seen` (it records today's tips
     without checking them);
   - push a test commit to an `integ/` branch;
   - run `scripts/ci/k2-ci-poll.sh --once --dry-run` every few minutes,
     until it prints `→ pass` or `→ fail` for that commit. The statuses
     it would have posted are in `~/.local/state/k2-ci/logs/<sha>.log`.
4. **The job, then at once its token** (before its first tick, 2 minutes
   later; until then its statuses aren't posted):
   `k2 job add k2-ci-poll --cron '*/2 * * * *' --timeout 10m --workspace k2-ci -- bash scripts/ci/k2-ci-poll.sh --once`
   `k2 vault grant K2_CI_STATUSES_TOKEN --to job:k2-ci-poll --as env --env-name CI_STATUSES_TOKEN`
   Watch it with `k2 job logs k2-ci-poll`.
5. **Later:** branch protection on `k2-compute/*` is a separate decision
. `checks.yml` already runs only by hand.

The full, in-order list for mac-q is in "Ops checklist" at the end.

A Mac without `k2 job` can run the same poller from the LaunchAgent in
`scripts/ci/dev.k2.ci-poll.plist` (its header says how to install it).

### Why there is no shared sccache (measured 2026-10-24)

Nodes already keep a warm target dir per project slot, so a job at a
nearby commit recompiles only what changed. sccache only helps when that
dir is cold. On rig4-vps, a cold `cargo build -p k2-daemon` (dev) took
643 s without sccache, 696 s while filling an empty local cache and 549 s
from a warm one in a different checkout path (jobs get a fresh path each
time): 80% of Rust units and 27% of C/C++ units hit, and the long poles
(k2-core, k2-daemon, the links, cmake builds) never do. So: about 15% off
a cold build, 8% on to fill, nothing on a warm slot. A cache shared across
jobs would also be shared across the K2 servers that use a node, and a
CI-tier release build must never read objects another tenant could have
written. Not added; revisit only as a per-workspace, node-managed cache
dir that CI-tier jobs never mount.

## The Linux build gate (release.sh Step 0.6, build-app.sh Step 0)

`scripts/linux-build-gate.sh` proves the whole workspace, the `k2` Tauri
crate too, compiles warning-free on Linux before a release builds
anything. It runs as a K2 Compute job (`K2_LINUX_GATE=compute`, the
default): `cargo check --workspace --all-targets` at HEAD (plus
uncommitted changes, `--dirty`), on a Linux x86 node K2 picks among the
release workspace's grants (never arch-box), `--tier ci`, the pinned Rust,
the GTK/WebKit and ALSA headers, `--mem 24G` (peak 17.7G, job 20fbaea6), and it waits for the result.
No GitHub runner and no ssh box is involved. `K2_LINUX_GATE=ssh` is the
old way (rsync and ssh to the ship box) while that box exists;
`K2_SKIP_LINUX_GATE=1` skips it loudly. In a release the same check is
one of Step 0.5's gate jobs (with vitest, the typecheck, the web build and
the ratchet; the macOS cargo check runs on the release Mac). They are sent
before the signing approval and keep running while Steps 1–3 bump and
build; Step 3.9 collects them before anything goes to Apple (Step 4), and
the Windows build signs nothing until they pass. `K2_RELEASE_GATES=local`
runs them one after another on the release Mac at Step 0.5, as before.

## Linux release builds (release.sh)

`K2_LINUX_BUILDS` picks who builds the Linux files; `K2_COMPUTE_ARM`
(default `compute`) whether aarch64 is among them. release.sh sets the repo
variable `LINUX_BUILDS` itself, right before the tag push, to what the run
really did (it needs repo admin on the release Mac's `gh`; the pre-flight
checks that, or that the variable already has the right value).

| `K2_LINUX_BUILDS` | Repo variable `LINUX_BUILDS` (set by release.sh) | What happens |
|---|---|---|
| `compute` (default since 0.46.12) | `compute-all` | The compute-built x86_64 AND aarch64 files are the release. release.sh publishes them and signs both daemons on mac-q at Step 10.5. On the tag, `daemon-binaries.yml` builds nothing (only the installer job runs) and `app-linux.yml` skips. No release step waits on GitHub; Arch still builds on arch-box and isn't waited for. Needs a signer that accepts compute builds (see "Signing" below). |
| `compute`, aarch64 fell back (or `K2_COMPUTE_ARM=github`) | `compute` | x86_64 from compute; GitHub builds only aarch64, and Step 10.5 waits for it. |
| `github` | `github` | Pushing the tag starts `daemon-binaries.yml` and `app-linux.yml`. |
| `shadow` | `github` | As `github`, plus release.sh builds the Linux set on K2 Compute before the tag, checks it, and compares it with what GitHub built (Step 10.7). Publishes nothing from compute; a compute problem only warns. |

**Fallback, never silent.** In compute mode, whatever stops compute before
the tag (the pre-flight finds the signer's pins or the OAuth mode not
ready, a job fails or doesn't verify, the jobs aren't done in
`K2_COMPUTE_WAIT_MIN`, the tree check) sends that part to GitHub: an
x86_64 problem all of Linux, an aarch64 problem only aarch64. release.sh
prints a banner with the reason when it happens and repeats it in the
final summary; open jobs are cancelled and staged files removed.
`K2_COMPUTE_FALLBACK=0` stops the release instead (before the tag).

**The jobs** (Step 1.6c, at the release commit C, `--tier ci`, the pinned
Rust). L is a Linux build, V the verify build:

| Job | Node | What it builds |
|---|---|---|
| L1 | rig7-vps | `scripts/ci/build-linux-bins.sh x86_64`: the daemon, k2-node, the root helper and the App engine (`--mem 20G`) |
| L3 | rig8-vps | `scripts/ci/build-linux-app.sh`: deb, rpm and AppImage. The app links the native voice stack (on by default since 0.46.9), so the job asks for `sys:libasound2-dev` and `--mem 24G` (a release link needs at least 20G) |
| V1 | rig9-vps | the same as L1, a second time on another node (never L1's: submit refuses it in every mode) |
| L2 | rig10-vps | `scripts/ci/build-linux-bins.sh aarch64`: the aarch64 set, cross-compiled on the x86_64 node with zig (`cargo zigbuild`, glibc 2.28 floor). zig (its release tarball) and cargo-zigbuild (its crates.io source, built `--locked`) are fetched by the build and refused unless their sha256 is the one `scripts/ci/cross-pins.sh` pins; `build-info.json` records both hashes. No `rust@` need, so the node installs `rust-toolchain.toml`'s channel and its `aarch64-unknown-linux-gnu` target (a job can't add a target itself) |
| V2 | <release node> | the same as L2 on another node; must equal L2 byte for byte (never L2's node) |

`K2_COMPUTE_X86_NODE`, `K2_COMPUTE_APP_NODE` and `K2_COMPUTE_VERIFY_NODE`
change the nodes (`K2_COMPUTE_NODE` moves L1 and L3 together; never onto
V1's node, so `K2_COMPUTE_NODE=rig9-vps` needs another
`K2_COMPUTE_VERIFY_NODE`). `K2_COMPUTE_ARM_NODE` and
`K2_COMPUTE_ARM_VERIFY_NODE` move L2 and V2. Every job asks for 8 CPUs
(`K2_COMPUTE_CPUS`; the Ryzens' default of 4 roughly doubles a build). L1,
V1, L2 and V2 are `--exclusive`: each runs
alone on its node, so no other job, its own workspace's included, shares
its uid while the OAuth values are in its env. That needs the node
owner's share for the release server to allow `exclusive` (see the
ceremony doc); until it does, the controller refuses those submits, which
in shadow is only a warning. `K2_COMPUTE_EXCLUSIVE=0` sends them without
`--exclusive` in shadow and by-hand runs (such builds can't be signed);
compute mode refuses it at the pre-flight. None of the compute checks run
in github mode, and in shadow every one of them only warns.
`K2_COMPUTE_VERIFY_NODE=none` drops V1, with a loud warning.
`K2_COMPUTE_BINS_MEM` (x86_64 binaries, 24G), `K2_COMPUTE_ARM_MEM` (aarch64
binaries, 32G) and `K2_COMPUTE_APP_MEM` (the app, 24G) change the memory. The jobs
name their nodes on purpose (the dual build needs two different ones), so
they never land on arch-box.

**The checks** (Step 7.9c): after `k2 compute fetch --over-relay`,
`scripts/ci/compute_release.py check-job` checks each job:
- it ended done, with exit 0;
- the controller verified its receipt;
- it ran on a release node (`K2_COMPUTE_RELEASE_NODES`, default
  the list in `scripts/lib/compute-release.sh`: Debian-based nodes only);
- the receipt's commit and tree are C's, with nothing uncommitted;
- argv and `argv_sha256` match the command that was sent;
- every fetched byte matches the signed receipt and `build-info.json`;
- the version is right.

It then runs read-only byte checks: ELF arch, exactly one build marker,
no test keys, ptyd embedded, and the OAuth mode (`compute` requires
`baked`).

V1 must come from another node than L1 (by name, and by each signed
receipt's `node_fp`), and equal L1 byte for byte for the daemon, the root
helper, k2-node and the App engine: the last three run as root on customer
boxes, and the daemon is the file the signing user signs from compute
(0.46.9's shadow run reproduced it). Any difference fails the collect.

**Running a compute release.** Before the first one:
- the release checkout's workspace on <build Mac> (`$WS`, `<your-workspace>`:
  its own handle, read as in the ops checklist's A.0) needs grants
  with `--ci` on every release node (`K2_COMPUTE_RELEASE_NODES`; `--ci` also allows
  `--exclusive`; on a node mac-q shares, its share needs `exclusive`);
- each release node has `kernel.yama.ptrace_scope >= 1`;
- the OAuth vault grants below exist (L1, V1, L2 and V2's nodes);
- the release Mac's `gh` is a repo admin (release.sh sets `LINUX_BUILDS`);
- a signer that accepts compute builds (below).

Then run `./scripts/release.sh <version>` (compute is the default).

Every compute problem up to Step 9 sends that part to GitHub before
anything is pushed or tagged (see "Fallback" above). Then:
- **Step 8.5** stages the verified files in `daemon-dist` (an earlier
  run's staged files are removed first, in every mode).
- **Before Step 8.9 pushes**, the release commit's tree must equal C's.
- **Step 9** publishes every staged file but the two daemons in the one
  `gh release create`.
- **Step 10.5** runs `scripts/sign-daemon.sh <v> --from-dir <daemon-dist>
  --compute-verdict <audit dir>`: each daemon is signed (U1 and U2) only
  if an ok verdict lists its exact bytes for the tag's tree. Then they,
  their signatures and the `linux-*` manifest keys go up (aarch64 from
  GitHub's attested build only when it fell back). The root helper, node
  and engine, already on the release, are signed with the root-helper key,
  as before.
- **Step 10.6** checks deb, rpm and AppImage against
  `SHA256SUMS-linux-x86_64.txt` once; the Arch package isn't waited for
  (the summary says when it's still building).

A `K2_RELEASE_RESUME` run submits the jobs again at Step 7.9c.

**Signing.** Since 0.46.6 the update keys live with the signing user
(`K2_SIGNER=k2sign`, `scripts/k2sign/`). Compute verdicts are written by
the release user and trust the controller, so they are no evidence for
it (prd-signing-user-v1 A4). Instead (S3b), Step 10.5 hands the signer
L1's and V1's **node-signed receipts** (and L2's and V2's when aarch64
came from compute: `--arches x86_64,aarch64`) and the commit object L1
built (`compute_release.py evidence-bundle`, `k2sign compute-evidence`).
The signer signs a compute-built daemon only when all of these hold, each
checked by the signer itself (aarch64: the `_aarch64` policy lines, with
L2 and V2 in place of L1 and V1):
- each receipt's signature verifies with a node key pinned in
  `/usr/local/etc/k2sign/compute-pins` (root, `k2sign-admin
  pin-compute-node`), never a key the caller sends;
- each receipt names the pinned controller (this Mac's K2) and the
  release build command, ended done/exit 0, with no `--dirty`, no
  `--cache` and no env beyond the build's own (`BUILD_OAUTH` included:
  a placeholder daemon never ships);
- the job's **plan** (in the bundle; the receipt only carries its digest)
  hashes to the receipt's `plan_digest`, has no field the signer doesn't
  know, and ships nothing that changes the build: no `--with`, no
  `src_path`, no `cwd`, no `--cache`; needs exactly
  `rust@<pin> cmake@3 sys:pkg-config sys:zlib1g-dev` (the pin read from
  `rust-toolchain.toml` at the tag, on GitHub; aarch64: `cmake@3
  sys:pkg-config sys:zlib1g-dev`, no `rust@`, no zig) and no other
  packages; env
  exactly `BUILD_COMMIT`/`BUILD_TREE` set to what it built; artifacts
  `dist/*`;
- each job was a **secret job** (the Gmail id and secret from the vault,
  plus the optional Microsoft id; the same set on L1 and V1), so it built
  in its own target with its own `CARGO_HOME` and sccache: the receipt
  says `warmth: private`. Release builds never fork a cache generation
  (their receipts stay `private`); with cache generations on a node, only
  a *non-release* secret job running as a per-job uid starts from a copy
  of the trusted cache, and it saves nothing back (k2 study compute,
  CACHE GENERATIONS). `K2_COMPUTE_OAUTH=env` or `placeholder` builds
  are refused (the pre-flight says so first). The rustc that ran is the pin;
- each job built the tree GitHub's tag `v<x>` has, at the tag commit or
  at a commit (hashed by the signer) with that tree whose only parent is
  the base commit the Touch ID approval named;
- both jobs started after this version's first approval (and within
  `compute_receipt_max_hours`), and a receipt registered for one version
  is refused for another;
- each job's plan is `exclusive` (alone on its node while it held the
  OAuth values);
- L1 and V1 ran on two different pinned nodes and their receipts list
  the same sha256 for every `compute_dual_names` file: the daemon, the
  root helper, k2-node and App engine (V1). The signer's policy won't load
  if a compute-signed asset isn't in that list;
- the bytes on stdin are the `dist/k2-daemon-linux-x86_64` L1's receipt
  lists (aarch64: the `dist/k2-daemon-linux-aarch64` L2's lists);
- aarch64 only: the bundle carries L2's and V2's `build-info.json`, whose
  bytes are the `dist/build-info.json` in each node-signed receipt, and it
  records the zig tarball and cargo-zigbuild crate sha256 the policy pins
  (`compute_aarch64_zig_sha256`, `compute_aarch64_zigbuild_sha256`, equal
  to `scripts/ci/cross-pins.sh`). Without them, no aarch64 daemon is
  signed from compute; `k2sign compute-pins` names them, and the
  pre-flight sends aarch64 to GitHub when the signer doesn't.

Once a version has compute evidence, its x86 daemon signs only on it
(no fallback to an attestation), and the evidence is never replaced: the
same bundle again is checked and kept, another one is refused, until root
runs `k2sign-admin clear-compute-evidence <version>` (audited), for new
evidence or the GitHub fallback. `k2sign compute-rehearse` runs every
check but the tag on a shadow run's receipts against the real pins
(read-only), for the ceremony and before a release. An aarch64 daemon
signs from compute only when the registered evidence has L2 and V2;
otherwise it needs GitHub's attestation. The pre-flight
(`k2_compute_signer_check`) sends Linux (or only aarch64) to GitHub before
any build unless the signer has the controller and the release nodes
pinned and the verify nodes are set. Pinning is in
`docs/release/updater-key-ceremony.md`, "K2 Compute builds (S3b)".
`shadow` needs none of this (nothing from compute is signed).

**GitHub on purpose:** `K2_LINUX_BUILDS=github ./scripts/release.sh <v>`
(release.sh sets the repo variable back to `github` before the tag). With
`K2_COMPUTE_FALLBACK=0` a compute problem stops the release; then re-run
with `K2_LINUX_BUILDS=github`, adding `K2_RELEASE_RESUME=8` if the Mac
build and notarization already finished (release.sh prints the right
line).

**OAuth** (`K2_COMPUTE_OAUTH`):
- **`secret`** (the default): the Gmail client id and secret, plus the
  Microsoft client id when the release Mac's `.env` has one, come from
  the vault with `--secret NAME=BUILD_*`. Only the names are in the job
  plan; the values are sealed to the node when the job starts.
- **Vault names and grants:** `K2_GMAIL_CLIENT_ID`,
  `K2_GMAIL_CLIENT_SECRET` and (optional) `K2_MICROSOFT_CLIENT_ID`, in
  the release workspace (`$WS`, the checkout's own handle; A.0 below).
  Only a person grants them, per node:
  `k2 vault grant K2_GMAIL_CLIENT_ID --scope "ws:$WS" --to "compute:$WS/<release node>" --as env --env-name BUILD_GMAIL_CLIENT_ID`
  (and the same for the others, as `BUILD_GMAIL_CLIENT_SECRET` and
  `BUILD_MICROSOFT_CLIENT_ID`). A grant can't use a `K2_*` env name; the
  job asks for the `BUILD_*` name and the build script maps it back.
- **`env`:** this Mac's values with `--env`. They are stored in the job
  plan, so use it for tests only.
- **`placeholder`:** builds without the values, for a shadow run by
  hand. Such a daemon can't match GitHub's and never ships.
- Job env names never start with `K2_`: K2 Compute refuses those
  (`env_k2_reserved`).

**Paths and the compiler:** every Linux builder remaps its paths
(`scripts/ci/repro-build-env.sh`) and uses the pinned Rust, so two
builders produce the same bytes. If they don't match, the shadow report
(`shadow-report.json`) lists each differing ELF's toolchain lines
(`rustc version …`, `GCC: …`). The deb, rpm and AppImage carry archive
timestamps, so they aren't expected to match.

**Audit:** `~/k2-release-audit/<v>/compute/` keeps the receipts,
verdicts, `summary.txt` and the shadow report.
`scripts/ci/shadow-linux-builds.sh <tag>` runs the shadow steps after a
tag.

## 0.46.9 shadow, then 0.46.10 compute

1. **0.46.9: `K2_LINUX_BUILDS=shadow ./scripts/release.sh 0.46.9`.** The
   repo variable `LINUX_BUILDS` stays unset (or `github`), so GitHub builds
   and publishes Linux as before. release.sh also builds L1, L3 and V1 on
   the Ryzens at the release commit, verifies them (receipts, bytes, V1 =
   L1), and at Step 10.7 compares every file with GitHub's by hash. Shadow
   never holds the release up: a compute problem only warns, and jobs
   still running after `K2_COMPUTE_WAIT_MIN` (60) are collected at 10.7.
   Read `~/k2-release-audit/0.46.9/compute/summary.txt` and
   `shadow-report.json`. Needs the OAuth grants (or
   `K2_COMPUTE_OAUTH=placeholder`, which can't match GitHub's daemon).
2. **What to look for:** the daemon, root helper, k2-node and engine
   identical in V1 and L1 (required); the daemon identical to GitHub's
   (same pin, same remap, same OAuth values); deb, rpm and AppImage differ
   (archive timestamps; not expected to match). A differing ELF lists its
   `rustc`/`GCC` lines.
3. **0.46.10: compute mode,** once S3b is installed on the signing Mac
   and its sitting is done (`docs/release/updater-key-ceremony.md`, "K2
   Compute builds (S3b)": install.sh, the pins, the rehearsal), mac-q's
   running K2 has the S3b receipt route (the rehearsal checks it), and the
   0.46.9 report is clean: `gh variable set LINUX_BUILDS -b compute`, then
   `K2_LINUX_BUILDS=compute ./scripts/release.sh 0.46.10`. Fallback as
   above.

A dry run of the shadow builds for any commit, with no bump, tag, signing
or publishing: `bash scripts/lib/compute-release.sh --shadow-only <sha>`.

## Ops checklist (mac-q, for 0.46.9 and 0.46.10)

Run in this order. "Owner" steps need the owner (a person) in a K2 terminal
or GUI shell on mac-q. Nothing here needs a GitHub runner.

**A. Rust and the release checkout**
0. The release checkout's workspace handle, for every command below that
   says `$WS` (`<your-workspace>`: the handle the WS line prints). It is
   per server, so don't assume it: on <build Mac> it may not be the name
   you expect, and that name may be a different workspace.
   From the release checkout, this reads the handle of the workspace whose
   folder is the checkout; check that it prints the handle you expect (and
   not `WS=`) before you paste anything that uses it:
   `WS="$(k2 workspace list --json | python3 -c 'import json,os,sys; t=os.path.realpath(sys.argv[1]); print(next((w["handle"] for w in json.load(sys.stdin)["workspaces"] if os.path.realpath(w.get("path") or "") == t), ""))' "$(git rev-parse --show-toplevel)")"; echo "WS=$WS"`
1. `rustup toolchain install 1.99.1 --profile minimal -c rustfmt,clippy`
   (release.sh Step 0.4 also does this).
2. Grant the release workspace the Linux nodes, with CI (owner):
   `for n in $(bash -c '. scripts/lib/compute-release.sh; k2cr_release_nodes' | tr , ' '); do k2 compute grant $n --workspace "$WS" --ci --max-time 2h --max-parallel 3 --max-queued 20 --max-disk 200G; done`
   (the release nodes `scripts/lib/compute-release.sh` lists). Don't grant
   it a node outside that list. `k2 compute nodes` (from the
   release checkout) must list them.

3. Node packages (K2 Web, on every CI and release node; the release nodes
   are the list in `scripts/lib/compute-release.sh`): the `sys:` packages
   the jobs ask for must be approved, or
   a job fails at once with `package_not_approved`. CI and the gate:
   `pkg-config zlib1g-dev libssl-dev libasound2-dev` plus, for the gate
   and L3, `libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev
   librsvg2-dev libxdo-dev patchelf file xdg-utils`. Also approve
   `shellcheck` on every CI node, so a shellcheck step can ask for
   `sys:shellcheck`. Until then, `--needs aqua:koalaman/shellcheck@v0.10.0`
   works today (job 288ebba1).

**B. OAuth values for the release builds (owner, release checkout)**
1. `(set -a; . ./.env; set +a; printf %s "$K2_GMAIL_CLIENT_ID" | k2 vault set K2_GMAIL_CLIENT_ID --scope "ws:$WS" --kind generic --delivery env; printf %s "$K2_GMAIL_CLIENT_SECRET" | k2 vault set K2_GMAIL_CLIENT_SECRET --scope "ws:$WS" --kind generic --delivery env)`
   and the same for `K2_MICROSOFT_CLIENT_ID` if `.env` has a real one.
2. For each of rig7-vps, rig8-vps, rig9-vps:
   `k2 vault grant K2_GMAIL_CLIENT_ID --scope "ws:$WS" --to "compute:$WS/<node>" --as env --env-name BUILD_GMAIL_CLIENT_ID`
   `k2 vault grant K2_GMAIL_CLIENT_SECRET --scope "ws:$WS" --to "compute:$WS/<node>" --as env --env-name BUILD_GMAIL_CLIENT_SECRET`
   (and `K2_MICROSOFT_CLIENT_ID` as `BUILD_MICROSOFT_CLIENT_ID`).
3. Try it with no release:
   `bash scripts/lib/compute-release.sh --shadow-only "$(git rev-parse HEAD)"`
   must end with every job verified.

**C. The CI poller (owner)**
1. `git clone git@github.com:Alakazam-211/K2.git ~/k2-ci/K2` (gh or ssh
   auth; no token in the URL).
2. `k2 agent hire ~/k2-ci/K2 --name k2-ci --mode off --no-wiki --no-agents-md --dry-run`,
   then the same without `--dry-run`.
3. `for n in rig7-vps rig8-vps rig9-vps rig10-vps; do k2 compute grant $n --workspace k2-ci --ci --max-time 2h --max-parallel 2 --max-queued 20 --max-disk 200G; done`
   then `k2 compute grants --workspace k2-ci`: exactly those four. Never
   rig12-vps or arch-box.
4. In a K2 terminal of `k2-ci`, from `~/k2-ci/K2`:
   `bash scripts/ci/k2-ci-poll.sh --mark-seen`, push a test commit to an
   `integ/ci-smoke` branch, then `bash scripts/ci/k2-ci-poll.sh --once --dry-run`
   every few minutes until it prints `→ pass` or `→ fail`.
5. The job, then at once its token. The vault item lives in workspace
   `corvinax`; if a grant across workspaces is refused, first
   `k2 vault send K2_CI_STATUSES_TOKEN --to k2-ci`.
   `k2 job add k2-ci-poll --cron '*/2 * * * *' --timeout 10m --workspace k2-ci -- bash scripts/ci/k2-ci-poll.sh --once`
   `k2 vault grant K2_CI_STATUSES_TOKEN --to job:k2-ci-poll --as env --env-name CI_STATUSES_TOKEN`
6. `k2 job run k2-ci-poll`, then `k2 job logs k2-ci-poll`. On the next
   push to main, `k2-compute/web`, `help-native`, `rust-check`, `rust-test`
   and `audit` show on the commit.
7. When the CI scripts change on main: `git -C ~/k2-ci/K2 pull --ff-only`.
   The poller runs that checkout's scripts; each check runs its own
   commit's `scripts/ci/checks.sh`.

**D. GitHub repository variables**
- `LINUX_BUILDS`: leave unset (or `github`) for 0.46.9 (shadow). For
  0.46.10: `gh variable set LINUX_BUILDS -b compute --repo Alakazam-211/K2`
  just before the release; back with `-b github` to fall back.
- `CHECKS_ON_GITHUB`: no longer used (`checks.yml` runs only by hand). If
  it was set: `gh variable delete CHECKS_ON_GITHUB --repo Alakazam-211/K2`.

**E. Turning the poller off**
- Pause: `k2 job disable k2-ci-poll` (resume: `k2 job enable k2-ci-poll`).
- Stop a run in progress: `k2 job kill k2-ci-poll`.
- Remove it and its token grant: `k2 job rm k2-ci-poll`.
- Jobs already sent keep running; cancel them with `k2 compute cancel <job>`
  (list: `k2 compute jobs --workspace k2-ci`). In-flight records stay in
  `~/.local/state/k2-ci/inflight/`; a later pass reaps them, or delete
  that folder to forget them.

## K2 Compute features this uses

- **Relay cap:** `k2 compute fetch --over-relay` pulls files over 100 MB
  through the relay, up to the 500 MB the node will collect.
- **CI tier:** `--tier ci` (the same as `--gate`) runs first in every
  queue. The node policy `gate_reserved_slots` exists but isn't used
.
- **Disk guard:** a CI-tier job is stopped for `disk_low` only when no
  other job is left to stop.
- **Cache generations** (prd-compute-blacksmith-class-v1, slices B1/B2;
  the node owner's `sudo k2-node admin cache-gens on`, protocol 10): a CI
  check of a trusted branch (`k2 ci cache trust`, default `main`), from a
  watched push or a commit the remote's branch has, saves the shared
  "trusted" build cache when it passes; every other non-release job
  (including `run-checks.sh`) saves only its own scratch copy and forks
  automatically once a node advertises `cache-gens`. Placement prefers
  the node whose trusted head is the commit, or an ancestor within 50
  commits. On Linux, O(1)/CoW forks require btrfs or XFS with `reflink=1`
  under `/var/lib/k2node` (ext4 falls back to full copy) and a current
  `k2-node-admin` executor advertising `gens_wall`; macOS APFS uses
  `clonefile` natively. Release builds (`receipt_v = 2`) never use cache
  generations and always keep `warmth == "private"`.
