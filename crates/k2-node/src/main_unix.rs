use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::ExitCode;

use k2_node::config;
use k2_node::node::{Node, NodeOptions, NODE_VERSION};
use k2_node::paths::{default_home, Layout, DEFAULT_CONFIG_DIR};
use k2_node_proto::frames::Control;
use k2_node_proto::pairing::EnrollString;
use k2_brand::PRODUCT_NAME;

const USAGE: &str = r#"k2-node — K2 compute node runtime

Install (root, once; the installers are inside this binary):
  sudo k2-node setup [--private-home | --no-private-home] [--human USER]
                     [--allow-packages "libssl-dev pkg-config"] [--package-policy list|profiles|official]
                     [--controller URL --enroll - --name NAME < code-file]
                     [--remote-admin off|policy|full] [--no-job-wall]
  Remote admin defaults to policy (asked, policy preselected; a first install
  without a terminal takes policy): K2 keeps the node updated and healthy.
  Linux turns the job wall on (installs the acl package if missing);
  --no-job-wall is the explicit way out. Nodes on 0.46.3 or older need this
  0.46.4 install once by hand before remote updates work.
  sudo k2-node uninstall
  sudo k2-node setup --sim [--server <slot|label>] [--private-home]
                     iPhones on this Mac for your own servers (Xcode and an iOS runtime first;
                     k2-node sim status says what's missing; --remove takes it away)
  sudo k2-node sim enable|disable --server <slot|label>    iPhones for one of your own servers
  Over SSH: one sudo call, password on stdin (never in argv):
    ssh host 'sudo -S -p "" /path/to/k2-node setup --no-private-home …' < password-file
    (the password comes from stdin, e.g. a secret file you delete after)

  k2-node run [--home DIR] [--config-dir DIR] [--dev [--allow-fake-clock]]   (tests: K2_NODE_FAKE_CLOCK_OFFSET=+600 moves a --dev node's clock)
  k2-node enroll --controller <https://you.k2.dev> (--enroll - < code-file | --ticket T) --name <name>
                 [--label k=v]... [--home DIR] [--force [--drop-servers]]
                 (on a shared node --force would drop the other servers: to change the
                  owner and keep them, sudo k2-node servers owner <server>)
  k2-node request --controller URL (--enroll - < code-file | --ticket T) --name NAME [--config-dir DIR]
                 (the machine owner: ask the running node to enroll itself)
  Enroll codes (CODE.FP, e.g. ABCDE-FGHJK.0123456789abcdef) stay out of argv, where ps
  shows them to every user: --enroll - / --code - reads one line from stdin, or leave
  the flag out and set K2_NODE_ENROLL_CODE (sudo --preserve-env=K2_NODE_ENROLL_CODE …).
  --enroll CODE.FP / --code CODE.FP still work but are visible in ps while they run.
  k2-node tools install <need>... [--home DIR]   (as the node user: node@22 python@3.12 rust@stable cargo-nextest sys:pkg-config)
  k2-node tools list [--home DIR] [--json]
  k2-node packages list | allow <pkg>... | disallow <pkg>... | install <pkg>...   (all but list: root)
  sudo k2-node packages policy <own|server> [level=list|profiles|official] [profiles=a,b] [max_install_mb=N]
                 which packages each server's jobs may install here without asking you:
                 list = only the approved list; profiles = plus K2's profiles you name
                 (tauri-linux, rust-gui-ci, build-base, k2-workspace, gpu-headless); official = anything
                 from the distro's signed repos except K2's deny list. Anything else
                 reaches you as a request in K2 (Settings → Compute → Approvals).
  k2-node status [--home DIR] [--json]
  k2-node pause [--now] [--by NAME] [--config-dir DIR]     (machine owner: root or k2nodectl)
  k2-node drain [--by NAME] [--config-dir DIR]
  k2-node resume [--by NAME] [--config-dir DIR]
  k2-node policy show [--config-dir DIR] [--home DIR]
  k2-node policy set key=value... [--config-dir DIR] [--home DIR]
  k2-node gc [--older-days N] [--toolchains] [--no-wait] [--config-dir DIR] [--home DIR]
                 (machine owner) free disk now: ended jobs' folders and idle warm build
                 caches older than N days (default 0 = all); --toolchains also clears
                 download caches when no job runs. Running jobs are never touched.

More than one K2 server (0.46.3; the machine owner, at this machine):
  k2-node servers [list] [--json]                        every server this node serves
  sudo k2-node servers add --url URL --code - [--trust own|team] [--for 7d|none]
                 [--weight N] [--max-running N] [--max-queued N] [--cpu-hours N] [--max-time 2h]
                 [--cpus N] [--mem 8G] [--disk 40G] [--network on|no-lan|none] [--gate] [--exclusive]
                 < code-file   (the code on stdin; or K2_NODE_ENROLL_CODE, see Enroll codes above)
  k2-node servers limits <server> [--cpus N] [--mem 8G] [--disk 40G] [--cpu-hours N] [--max-time 2h]
                 [--weight N] [--max-running N] [--max-queued N] [--network on|no-lan|none]
                 [--gate] [--exclusive] [--for 7d|none]
                 (the add flags; key=value works too: cpus=8 mem=32G cpu-hours=48)
  k2-node servers pause|resume <server>
  sudo k2-node servers revoke <server> [--now] [--wipe]
  sudo k2-node servers owner <server> --fp FP [--old keep|revoke] [--caches move|wipe] [--now]
                 make another of your own servers on this node its owner (it must be active,
                 confirmed and online): after a drain (--now stops running jobs), the two swap
                 slots, caches move with their server (or --caches wipe), root re-pins admin.toml.
                 The old owner stays as one of your servers (--old revoke: it leaves)
  sudo k2-node servers owner --resume                    finish an owner change that stopped
  sudo k2-node servers owner --abort                     undo an owner change stuck before the node's swap (after it: --resume)
  sudo k2-node servers prune                             promote confirmed adds, drop stale ones, wipe due slots now
  sudo k2-node servers max <1-8|none>                    cap the servers this node takes, yours included (default: none, up to 8)
  (<server> is a label, e.g. node-1.k2.dev, or slot:<n>; the new server mints CODE.FP
   with `k2 compute node add <this node>`; then read it the SAS that `servers` shows)
  k2-node install-files --os linux|macos --binary PATH --home DIR --config-dir DIR --user NAME --group NAME --out DIR
  k2-node check-home <dir>        (installer: refuse a home that runs K2)
  k2-node version

Remote admin (prd-k2-node-admin-v1; root, at this machine):
  sudo k2-node admin level off|policy|full      raise or lower remote admin (raising: here, or the owner's
                                                 own K2 on this machine, also over K2 Connect; never an agent).
                                                 policy: keep it updated and healthy, and share it with servers
                                                 the owner picks (each share signed by the owner in person)
  sudo k2-node admin pin                         pin the enrolled controller's key for the executor
  sudo k2-node admin init [--level L] [--auto-update follow|off]   (installer)
  sudo k2-node admin audit [--tail N] [--json]   check + print the root audit chain
  k2-node admin status                           what the root executor says
  k2-node admin serve --config-dir D --state-dir S --home H --binary B   (the root executor; started by systemd/launchd)
  sudo k2-node admin job-user <name>             Linux: jobs run as <name> in a walled unit (setup: k2job)
  k2-node admin homes [--json]                   home folders other users (and unwalled jobs) can read
  sudo k2-node admin homes --fix [--yes]         make them private (chmod 700); asks first unless --yes
  sudo k2-node admin job-uid on|off              CI on compute (preview, off by default): a throwaway uid
                                                 per secret job of a protocol-9 server (Linux, job wall)
  sudo k2-node admin lane-secrets on|off         CI on compute (preview, off by default): secret env for a
                                                 server on a lane in root's lanes file (not only trust own)
                                                 Both: restart k2-node-admin and k2-node afterwards
  sudo k2-node admin cache-gens on|off           keep cache generations (off by default): each job starts
                                                 from a copy of the last good build and never writes the
                                                 shared copy. Needs the job wall and a home that clones
                                                 (APFS, XFS reflink=1, btrfs; --allow-copy to skip that).
                                                 Restart k2-node afterwards
  sudo k2-node admin gpu on [--device <pci>|all] [--server <server>]...
                                                 GPU jobs (off by default; Linux, job wall): a job that asks
                                                 --gpu gets one GPU's render node, alone. Every supported GPU
                                                 unless --device. It is on for your own server at once; name
                                                 each other server with --server (its label from k2-node
                                                 servers list, e.g. acme.k2.dev; repeatable). On every server,
                                                 agents also need a grant with --gpu (k2 compute grant <node>
                                                 --workspace <ws> --gpu, by that server's owner or an Admin). Runs a self-test, and warns that a GPU fault can
                                                 end the desktop session. Never a display (card) node or
                                                 /dev/kfd; NVIDIA isn't supported yet. On an APU a GPU job's
                                                 --gpu-mem (default 2G) is reserved beside its --mem, and root
                                                 reads its own GPU memory (DRM fdinfo) so the node stops it
                                                 above that (failed/gpu_mem_cap)
  sudo k2-node admin gpu off [--device <pci>] [--server <server>]
                                                 turn GPU jobs off (all, one GPU, or one server); new starts
                                                 see it at once, a running GPU job keeps its device until it ends
  k2-node admin gpu status [--json]              every GPU: on or off, for whom, its last lease
  sudo k2-node admin gpu usage --unit <unit> [--json]
                                                 the GPU memory a job unit's own processes hold now (their DRM
                                                 fdinfo; what the node watches a GPU job's --gpu-mem against)

The job wall (0.46.3): Linux jobs run as k2job in a sandboxed systemd unit; macOS
jobs run under a Seatbelt profile. Neither can read the node's key or state or
people's home folders, and network = "none" keeps them off the network. On by
default (0.46.4); a node without it: sudo k2-node setup, or from K2
`k2 compute node wall <node>` (remote admin policy).
  k2-node wall-probe [--read P]... [--list D]... [--connect IP:PORT]... [--syscall NAME]...   (tests: what this process can reach)

Agents never run this: they use `k2 compute` on their K2 server."#;

/// The verbs after the command (`k2 compute …`) in k2-node's own text: where
/// the command's name is rewritten to this build's.
const NODE_VERBS: &[&str] = &["compute"];

/// [`USAGE`] in this build's names (the command, the product, the sign-in
/// service, the example hosts): `k2_brand::brand_text::this_build`, the
/// rename k5's pages get. In our brand the text itself.
/// scripts/gen-cli-explorer-catalog.mjs reads USAGE as written for our
/// brand's catalog, and what this prints for a brand's own.
fn usage() -> String {
    k2_brand::brand_text::this_build(USAGE, NODE_VERBS)
}

/// One of k2-node's own messages in this build's names, as [`usage`].
fn branded(text: &str) -> String {
    k2_brand::brand_text::this_build(text, NODE_VERBS)
}

/// Marks an error already in this build's names that carries data a person
/// must read as it is: a server's label is that server's name in every
/// brand (`zoe.k2.dev` stays `zoe.k2.dev` in a K5 build). [`shown`] prints
/// it unchanged.
const AS_IS: char = '\u{1}';

/// k2-node's own `template` in this build's names, with each `{name}` slot
/// then filled from `data` untouched, marked [`AS_IS`].
fn branded_with(template: &str, data: &[(&str, &str)]) -> String {
    let mut text = branded(template);
    for (slot, value) in data {
        text = text.replace(&format!("{{{slot}}}"), value);
    }
    format!("{AS_IS}{text}")
}

/// An error as printed: k2-node's own words in this build's names; one
/// [`branded_with`] made as it is.
fn shown(e: &str) -> String {
    e.strip_prefix(AS_IS).map_or_else(|| branded(e), str::to_string)
}

struct Args {
    flags: BTreeMap<String, Vec<String>>,
    switches: Vec<String>,
    positional: Vec<String>,
}

const SWITCHES: &[&str] = &[
    "--dev",
    "--json",
    "--now",
    "--force",
    "-h",
    "--help",
    "--private-home",
    "--no-private-home",
    "--sim",
    "--remove",
    "--no-job-wall",
    "--no-package-installs",
    "--reenroll",
    "--nextest",
    "--fix",
    "--yes",
    "--gate",
    "--exclusive",
    "--wipe",
    "--allow-fake-clock",
    "--test-job-holder",
    "--toolchains",
    "--no-wait",
    "--resume",
    "--drop-servers",
    "--allow-copy",
];

fn parse(args: &[String]) -> Result<Args, String> {
    let mut a = Args { flags: BTreeMap::new(), switches: vec![], positional: vec![] };
    let mut i = 0;
    while i < args.len() {
        let s = &args[i];
        if SWITCHES.contains(&s.as_str()) {
            a.switches.push(s.clone());
        } else if let Some(name) = s.strip_prefix("--") {
            let (k, v) = match name.split_once('=') {
                Some((k, v)) => (k.to_string(), v.to_string()),
                None => {
                    i += 1;
                    let v = args.get(i).ok_or_else(|| format!("--{name} needs a value"))?.clone();
                    (name.to_string(), v)
                }
            };
            a.flags.entry(k).or_default().push(v);
        } else {
            a.positional.push(s.clone());
        }
        i += 1;
    }
    Ok(a)
}

impl Args {
    fn get(&self, k: &str) -> Option<&str> {
        self.flags.get(k).and_then(|v| v.last()).map(|s| s.as_str())
    }
    fn need(&self, k: &str) -> Result<&str, String> {
        self.get(k).ok_or_else(|| format!("--{k} is required"))
    }
    fn has(&self, s: &str) -> bool {
        self.switches.iter().any(|x| x == s)
    }
    fn layout(&self) -> Layout {
        Layout::new(
            self.get("home").map(PathBuf::from).unwrap_or_else(default_home),
            self.get("config-dir").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(DEFAULT_CONFIG_DIR)),
        )
    }
}

fn is_root() -> bool {
    unsafe { libc::geteuid() == 0 }
}

/// The enroll code without argv (2026-10-28): `ps` shows a process's
/// arguments to every user on the machine, so a code typed as `--code
/// CODE.FP` was readable by anyone there for as long as the command ran.
pub const ENROLL_CODE_ENV: &str = "K2_NODE_ENROLL_CODE";

/// The enroll code for `--<flag>`: `--<flag> -` reads one line from stdin;
/// with no `--<flag>` at all, `$K2_NODE_ENROLL_CODE`; `--<flag> CODE.FP`
/// still works (it shows in `ps`). `None`: none given.
fn enroll_code_arg(a: &Args, flag: &str) -> Result<Option<String>, String> {
    enroll_code_from(a.get(flag), std::env::var(ENROLL_CODE_ENV).ok(), &mut std::io::stdin().lock(), flag)
}

fn enroll_code_from(flag_value: Option<&str>, env: Option<String>, stdin: &mut impl std::io::BufRead, flag: &str) -> Result<Option<String>, String> {
    use std::io::{BufRead as _, Read as _};
    let raw = match flag_value {
        Some("-") => {
            let mut line = String::new();
            stdin
                .take(1024)
                .read_line(&mut line)
                .map_err(|e| format!("--{flag} -: couldn't read the code from stdin ({})", e.kind()))?;
            if line.trim().is_empty() {
                return Err(format!("--{flag} -: stdin was empty; pipe the code in: --{flag} - < code-file"));
            }
            line
        }
        Some(v) => v.to_string(),
        None => match env {
            Some(v) if !v.trim().is_empty() => v,
            _ => return Ok(None),
        },
    };
    Ok(Some(raw.trim().to_string()))
}

fn passwd_home() -> Option<PathBuf> {
    unsafe {
        let pw = libc::getpwuid(libc::geteuid());
        if pw.is_null() || (*pw).pw_dir.is_null() {
            return None;
        }
        Some(PathBuf::from(std::ffi::CStr::from_ptr((*pw).pw_dir).to_string_lossy().into_owned()))
    }
}

/// CN25: never run as a user who runs K2 itself.
fn k2_files_in_home() -> Vec<String> {
    passwd_home().map(|h| k2_node::paths::k2_files_in(&h)).unwrap_or_default()
}

fn who(a: &Args) -> String {
    if let Some(b) = a.get("by") {
        return b.to_string();
    }
    std::env::var("SUDO_USER").ok().filter(|s| !s.is_empty()).unwrap_or_else(k2_node::node::current_user)
}

async fn cmd_run(a: &Args) -> Result<(), String> {
    if is_root() {
        return Err("k2-node never runs as root (jobs would run as root). Run it as the node user, e.g. k2node.".into());
    }
    // Secret-env (review A-M1): k2-node holds a secret job's value in memory
    // from release to spawn, and its redactor until the job ends. Not
    // dumpable: no core file, and no other process of the node user can
    // read its memory or environment through /proc or ptrace.
    #[cfg(target_os = "linux")]
    {
        // SAFETY: prctl with constant arguments.
        if unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) } != 0 {
            return Err(format!("prctl(PR_SET_DUMPABLE, 0): {}", std::io::Error::last_os_error()));
        }
    }
    let found = k2_files_in_home();
    if !found.is_empty() {
        if a.has("--dev") {
            eprintln!("WARNING: --dev: running as a user who runs {PRODUCT_NAME} ({}). Jobs still get a scrubbed env and their own HOME, but they can read this user's files. Dev/smoke only.", found.join(", "));
        } else {
            return Err(format!(
                "this user runs {PRODUCT_NAME} itself ({}). A compute node must run as its own user (k2node); see scripts/node/. (--dev overrides for local smoke tests.)",
                found.join(", ")
            ));
        }
    }
    let mut opts = NodeOptions::new(a.layout());
    opts.dev = a.has("--dev");
    // Tests only: hold each job in a `job-hold` process on Linux too, so a
    // dev node exercises adoption without root (a debug build, --dev, no
    // installed config; production Linux nodes use the job wall's units).
    if a.has("--test-job-holder") {
        if !k2_node::node::dev_test_exemption(opts.dev, &a.layout().config) {
            return Err("--test-job-holder is for test nodes only (a debug build with --dev)".into());
        }
        opts.job_holder = std::env::current_exe().ok();
    }
    if let Some(off) = fake_clock_offset(std::env::var(FAKE_CLOCK_ENV).ok().as_deref(), opts.dev, a.has("--allow-fake-clock"))? {
        eprintln!("WARNING: {FAKE_CLOCK_ENV}={off}: this test node's clock is off by {off} s (tests only)");
        opts.clock = std::sync::Arc::new(OffsetClock { inner: k2_node::ledger::SystemClock::new(), offset: off });
    }
    let node = Node::open(opts).await?;
    k2_node::nlog!("k2-node {NODE_VERSION} fp {} home {}", &node.key.fingerprint()[..16], node.layout().home.display());
    #[cfg(k2_node_test_broken)]
    {
        return Err("K2_NODE_TEST_BROKEN build: exiting at once (test-keys only)".into());
    }
    #[allow(unreachable_code)]
    node.spawn_background();
    {
        // No controller to shake hands with: starting is healthy enough
        // for a self-update's health gate (enrolled nodes mark it after
        // the attach, in the session).
        let pin = node.owner().pin.lock().unwrap().clone();
        if pin.map(|p| p.revoked).unwrap_or(true) {
            k2_node::admin::update::mark_healthy(&node.layout().home, true);
        }
    }
    let runner = tokio::spawn(k2_node::session::run_forever(node.clone()));
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).map_err(|e| e.to_string())?;
    tokio::select! {
        _ = term.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
        _ = runner => {}
    }
    // A restart the executor made (update, rollback, unit.restart: it marks
    // every one, naming this process's pid and start time, C3): the jobs it
    // stops end `node_update`, infra without a strike (V55). With `keep`
    // (the executor decided the next k2-node adopts, §5.5) this process
    // detaches instead: every job that can be found again (a wall unit or a
    // holder) keeps running and is left to the next process; the rest stop
    // with `node_update` (§5.4). An owner's stop, or any stop of a later
    // process, is a shutdown that stops every job (Q2).
    let me = std::process::id();
    let my_start = k2_node::util::process_start_time(me);
    let now = k2_node::util::now();
    let mark = k2_node::admin::update::update_mark_for(&node.layout().config, me, my_start, now);
    if let Some(m) = &mark {
        k2_node::nlog!("stopped by k2-node-admin ({}, cmd {})", m.what, m.cmd_id.as_deref().unwrap_or("-"));
    }
    // Nothing new starts from here: the capacity the stops free must not
    // start queued work during the shutdown.
    node.begin_shutdown();
    if mark.as_ref().is_some_and(|m| m.keeps_jobs_of(me, my_start, now)) {
        let (kept, stopped) = node.detach_for_update().await;
        k2_node::nlog!("detached {kept} job(s) for the next k2-node to adopt; stopped {stopped} that can't be adopted");
    } else {
        k2_node::nlog!("shutting down: stopping running jobs");
        let why = if mark.is_some() {
            k2_node_proto::share::codes::NODE_UPDATE
        } else {
            "node_shutdown"
        };
        node.stop_all(k2_node_proto::frames::JobState::Interrupted, why);
    }
    // Give jobs their SIGTERM grace (10 s) to finish and record a receipt.
    for _ in 0..60 {
        if node.running_ids().is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    node.set_status_state("offline", None, Some("k2-node stopped".into()));
    Ok(())
}

/// The other servers `servers.toml` lists (not revoked), by label, or
/// `None` when this node serves only its owner. A broken file is an error
/// (never read as "no others").
fn other_servers(config_dir: &std::path::Path) -> Result<Option<String>, String> {
    let Some(f) = k2_node::admin::servers::read_file(config_dir)? else { return Ok(None) };
    let others: Vec<String> = f
        .servers
        .iter()
        .filter(|e| e.slot != k2_node_proto::share::OWNER_SLOT && e.state != k2_node_proto::share::ShareState::Revoked)
        .map(|e| e.label.clone())
        .collect();
    Ok((!others.is_empty()).then(|| others.join(", ")))
}

async fn cmd_enroll(a: &Args) -> Result<(), String> {
    if is_root() {
        return Err("enroll as the node user (sudo -u k2node k2-node enroll …), not root".into());
    }
    let controller = a.need("controller")?;
    let code = if a.get("ticket").is_some() { a.get("enroll").map(str::to_string) } else { enroll_code_arg(a, "enroll")? };
    let cred = match (code.as_deref(), a.get("ticket")) {
        (Some(e), None) => k2_node::enroll::Credential::Code(EnrollString::parse(e).ok_or(
            "--enroll must look like ABCDE-FGHJK.0123456789abcdef (code . first 16 hex of the controller fingerprint)",
        )?),
        (None, Some(t)) => k2_node::enroll::Credential::Ticket(k2_node_proto::ticket::Ticket::decode(t)?),
        _ => return Err("pass --enroll <code> or --ticket <ticket>".into()),
    };
    let name = a.need("name")?;
    let mut labels = BTreeMap::new();
    for l in a.flags.get("label").cloned().unwrap_or_default() {
        let (k, v) = l.split_once('=').ok_or_else(|| format!("--label {l:?}: use key=value"))?;
        if k2_node_proto::host::shadows_host_label(k) {
            return Err(format!("--label {k} is set by the node itself"));
        }
        labels.insert(k.to_string(), v.to_string());
    }
    let layout = a.layout();
    layout.ensure()?;
    if let Some(p) = k2_node::identity::read_pin(&layout.pin())? {
        if !p.revoked && !a.has("--force") {
            return Err(branded_with(
                "already enrolled as {name} with {controller}; remove it on the controller first (or --force to replace)",
                &[("name", &p.name), ("controller", &p.controller_label())],
            ));
        }
        // MT37: on a shared node, `--force` would quietly stop serving every
        // other server (servers.toml still names the old owner). Moving the
        // owner is `servers owner`; dropping them is a choice said out loud.
        if !p.revoked && a.has("--force") && !a.has("--drop-servers") {
            if let Some(others) = other_servers(&layout.config)? {
                return Err(branded_with(
                    "this node also serves {others}. A re-enrol with --force would stop serving them until they're added again.\n\
                     To make another of your servers this node's owner and keep the rest: sudo k2-node servers owner <server> \
                     (or k2 compute node servers <node> owner <server> from the owner server).\n\
                     To re-enrol anyway and drop them: add --drop-servers.",
                    &[("others", &others)],
                ));
            }
        }
    }
    let key = k2_node::identity::load_or_create_key(&layout.key())?;
    let mut ws = k2_node::session::connect(controller, k2_node::session::ENROLL_PATH).await?;
    let done = k2_node::enroll::enroll_on(&mut ws, &key, controller, &cred, name, &labels, k2_node::util::now()).await?;
    k2_node::identity::write_pin(&layout.pin(), &done.pin)?;
    // Root keeps its own copy of the controller (admin.toml): a re-enrol
    // to another controller leaves it pinning the old one. On stderr, so
    // the first stdout line keeps its shape.
    let pin_note = k2_node::admin::cli::enroll_pin_note(&layout.config, &done.pin.controller_fp);
    // `join.sh` reads this first line (name, state, code): keep its shape.
    if done.state == "active" {
        println!("Enrolled as {} (active). Code: {}", done.pin.name, done.sas);
        if let Some(n) = pin_note {
            enroll_note(&n);
        }
        return Ok(());
    }
    println!("Enrolled as {} (pending). Code: {}", done.pin.name, done.sas);
    if let Some(n) = pin_note {
        enroll_note(&n);
    }
    println!("{}", branded(&format!("Confirm it on the controller: k2 compute node confirm {} {}", done.pin.name, done.sas.replace(' ', ""))));
    Ok(())
}

/// An enrol note on stderr, after stdout's first line is out (stdout is
/// block-buffered when it isn't a terminal; `2>&1` must keep the order).
fn enroll_note(n: &str) {
    use std::io::Write;
    let _ = std::io::stdout().flush();
    eprintln!("{n}");
}

fn cmd_status(a: &Args) -> Result<(), String> {
    let mut s = k2_node::status::read(&a.layout().status())?;
    k2_node::admin::servers::fill_sas(&a.layout(), &mut s.servers);
    if a.has("--json") {
        println!("{}", serde_json::to_string_pretty(&s).map_err(|e| e.to_string())?);
        return Ok(());
    }
    println!("k2-node {} (protocol {})  fp {}", s.version, s.protocol, s.node_fp.get(..16).unwrap_or(""));
    println!("state: {}{}", s.state, s.route.as_ref().map(|r| format!(" via {r}")).unwrap_or_default());
    if let Some(n) = &s.name {
        println!("name: {n}  controller: {}", s.controller.clone().unwrap_or_default());
    }
    if let Some(sas) = &s.sas {
        println!("waiting for confirmation on the controller, code {sas}");
    }
    println!("control: {}{}", s.control, s.control_by.as_ref().map(|b| format!(" (by {b})")).unwrap_or_default());
    if let Some(e) = &s.policy_error {
        println!("policy error: {e}");
    }
    if !s.unavailable.is_empty() {
        println!("unavailable: {}", s.unavailable.join(", "));
    }
    if let Some(l) = &s.holding_lock {
        println!("holding: {l}");
    }
    for l in &s.stale_locks {
        println!("stale lock (reported, not deleted): {l}");
    }
    println!("running: {}", if s.running.is_empty() { "-".to_string() } else { s.running.join(", ") });
    println!("caps: {}", if s.caps_hard { "hard (cgroups)" } else { "soft" });
    if let Some(line) = no_lan_line(s.no_lan.as_deref(), s.no_lan_proxies) {
        println!("{line}");
    }
    if !s.adopted.is_empty() {
        let mut by: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
        for a in &s.adopted {
            *by.entry(a.from.as_str()).or_default() += 1;
        }
        for (v, n) in by {
            println!("{n} job(s) started by k2-node {v} kept running through the update and were adopted");
        }
    }
    if let Some(e) = &s.spool_punch_error {
        println!("warning: this disk can't punch holes in job output files ({e}); a job's output file grows until the job ends");
    }
    if let Some(k) = s.clock_skew_secs.filter(|k| k.abs() > k2_node::status::SKEW_WARN_SECS) {
        println!("clock skew: this machine's clock is {k:+} s off the owner server's");
    }
    if let Some(e) = &s.servers_error {
        println!("servers.toml: {e}");
    }
    for l in &s.servers {
        println!("{}", server_line(l));
    }
    if let Some(e) = &s.last_error {
        println!("last error: {e}");
    }
    Ok(())
}

/// `k2-node status`'s no-lan line (prd-compute-mac-no-lan-v1 §5.7).
fn no_lan_line(fact: Option<&str>, proxies: u32) -> Option<String> {
    let running = if proxies > 0 { format!("; {proxies} running now") } else { String::new() };
    match fact? {
        "proxy" => Some(format!("no-lan: proxy (no-lan jobs reach the internet over HTTPS/TCP through a per-job proxy on loopback, never the local network{running})")),
        "none" => Some("no-lan: none (no-lan jobs get no network on this Mac: policy mac_no_lan = \"none\", or the proxy can't run here)".into()),
        _ => None,
    }
}

fn server_line(l: &k2_node::status::ServerLine) -> String {
    let mut s = format!("server slot {}: {}  {} ({}) · {}", l.slot, l.label, l.state, l.trust, l.link);
    if let Some(sas) = &l.sas {
        s.push_str(&branded(&format!(" · SAS {sas} (read it to {}'s owner: k2 compute node confirm <node> {})", l.label, sas.replace(' ', ""))));
    }
    if l.running > 0 {
        s.push_str(&format!(" · running {}", l.running));
    }
    if let Some(e) = l.expires_at {
        s.push_str(&format!(" · until {}", fmt_time(e)));
    }
    if let Some(k) = l.skew_secs.filter(|k| k.abs() > k2_node::status::SKEW_WARN_SECS) {
        s.push_str(&format!(" · clock skew {k:+} s"));
    }
    if let Some(e) = &l.last_error {
        s.push_str(&format!(" · {e}"));
    }
    s
}

fn fmt_time(t: i64) -> String {
    let left = t - k2_node::util::now();
    if left <= 0 {
        "ended".into()
    } else if left < 2 * 3600 {
        format!("in {} min", left / 60)
    } else if left < 2 * 86400 {
        format!("in {} h", left / 3600)
    } else {
        format!("in {} days", left / 86400)
    }
}

/// `7d`, `12h`, `30m`, `90s`, or `none` (Some(None)).
fn parse_for(v: &str) -> Result<Option<i64>, String> {
    if v == "none" {
        return Ok(None);
    }
    let (n, unit) = v.split_at(v.find(|c: char| !c.is_ascii_digit()).unwrap_or(v.len()));
    let n: i64 = n.parse().map_err(|_| format!("{v:?}: use e.g. 7d, 12h, 30m or none"))?;
    let mul = match unit {
        "d" => 86400,
        "h" => 3600,
        "m" => 60,
        "s" | "" => 1,
        _ => return Err(format!("{v:?}: use e.g. 7d, 12h, 30m or none")),
    };
    Ok(Some(n * mul))
}

/// `8G` / `8` → 8 (whole GB).
fn parse_gb(v: &str) -> Result<u32, String> {
    v.trim_end_matches(['G', 'g', 'B', 'b']).parse().map_err(|_| format!("{v:?}: use whole GB, e.g. 8G"))
}

/// Share changes from `--flag value` (add) or `key=value` (limits).
fn share_overrides(pairs: &[(String, String)], gate: bool, exclusive: bool) -> Result<k2_node_proto::share::ShareOverrides, String> {
    use k2_node_proto::share::{JobClass, Network, ShareOverrides};
    let mut o = ShareOverrides::default();
    let num = |k: &str, v: &str| v.parse::<u32>().map_err(|_| format!("{k}: {v:?} is not a whole number"));
    for (k, v) in pairs {
        match k.replace('-', "_").as_str() {
            "weight" => o.weight = Some(num(k, v)?),
            "max_running" => o.max_running = Some(num(k, v)?),
            "max_queued" => o.max_queued = Some(num(k, v)?),
            "cpu_hours" | "cpu_hours_day" => o.cpu_hours_day = Some(num(k, v)?),
            "max_time" | "max_job_secs" => o.max_job_secs = Some(parse_for(v)?.ok_or("max time can't be none")? as u64),
            "cpus" | "max_cpus" => o.max_cpus = Some(num(k, v)?),
            "mem" | "max_mem_gb" => o.max_mem_gb = Some(parse_gb(v)?),
            "disk" | "disk_gb" => o.disk_gb = Some(parse_gb(v)?),
            "network" => o.network = Some(Network::parse(v).ok_or_else(|| format!("network {v:?}: on, no-lan or none"))?),
            "top_class" => o.top_class = Some(JobClass::parse(v).ok_or_else(|| format!("top_class {v:?}: batch, interactive or gate"))?),
            "gate" => o.gate = Some(v == "true"),
            "exclusive" => o.exclusive = Some(v == "true"),
            other => return Err(format!("unknown share setting {other:?}")),
        }
    }
    if gate {
        o.gate = Some(true);
        o.top_class = Some(JobClass::Gate);
    }
    if exclusive {
        o.exclusive = Some(true);
    }
    Ok(o)
}

/// The share-limit flags `servers add` and `servers limits` take
/// (`--cpus 8`), and the keys `servers limits` also takes as `key=value`.
const LIMIT_FLAGS: &[&str] = &["weight", "max-running", "max-queued", "cpu-hours", "max-time", "cpus", "mem", "disk", "network"];

/// Flags `servers limits` takes besides [`LIMIT_FLAGS`].
const LIMITS_OTHER_FLAGS: &[&str] = &["for", "home", "config-dir", "state-dir", "by"];

/// `servers limits` arguments → (key, value) pairs: the `--flag value`
/// forms `servers add` uses and `key=value` positionals (the stored names
/// like `max_running` too), in that order. An unknown `--flag` or key is
/// refused, naming the valid ones; never silently ignored.
fn limits_pairs(a: &Args) -> Result<Vec<(String, String)>, String> {
    const KEY_ALIASES: &[&str] = &["cpu-hours-day", "max-job-secs", "max-cpus", "max-mem-gb", "disk-gb", "top-class", "gate", "exclusive", "priority"];
    let valid = || LIMIT_FLAGS.iter().map(|k| format!("--{k}")).collect::<Vec<_>>().join(", ");
    for k in a.flags.keys() {
        if !LIMIT_FLAGS.contains(&k.as_str()) && !LIMITS_OTHER_FLAGS.contains(&k.as_str()) {
            return Err(format!("servers limits: unknown flag --{k}; the limits are {} (or key=value, e.g. cpus=8)", valid()));
        }
    }
    let mut pairs = Vec::new();
    for k in LIMIT_FLAGS {
        if let Some(v) = a.get(k) {
            pairs.push((k.to_string(), v.to_string()));
        }
    }
    for kv in a.positional.iter().skip(3) {
        let (k, v) = kv.split_once('=').ok_or_else(|| format!("{kv:?}: use --key value or key=value (e.g. --cpus 8 or cpus=8)"))?;
        let norm = k.trim().replace('_', "-");
        if !LIMIT_FLAGS.contains(&norm.as_str()) && !KEY_ALIASES.contains(&norm.as_str()) {
            return Err(format!("servers limits: unknown limit {k:?}; the limits are {} (or key=value, e.g. cpus=8)", valid()));
        }
        pairs.push((k.trim().to_string(), v.to_string()));
    }
    Ok(pairs)
}

/// `k2-node servers …`: the machine owner's own `servers.*` (§9).
fn cmd_servers(a: &Args) -> Result<(), String> {
    use k2_node::admin::{config as acfg, servers};
    use k2_node_proto::share;
    let layout = a.layout();
    let state_dir = a.get("state-dir").map(PathBuf::from).unwrap_or_else(acfg::default_state_dir);
    let cfg = acfg::read(&layout.config.join(acfg::ADMIN_FILE)).ok().flatten();
    let macos = cfg!(target_os = "macos");
    let ctx = servers::Ctx {
        config_dir: layout.config.clone(),
        state_dir,
        home: layout.home.clone(),
        now: k2_node::util::now(),
        macos,
        walled: servers::node_walled(&layout, macos, true),
        tenant_wall: false,
        pinned_owner: cfg.as_ref().and_then(|c| c.controller.as_ref().map(|x| x.fp.clone())),
        node_user: cfg.map(|c| c.node_user).unwrap_or_else(|| acfg::default_node_user().to_string()),
        by: format!("local:{}", who(a)),
        root: is_root(),
    };
    // A `--dev` test node (the person running it owns everything; tests
    // and the S5 harness pass their own --state-dir) needs no sudo.
    let dev_node = k2_node::node::dev_test_exemption(k2_node::status::read(&layout.status()).is_ok_and(|s| s.dev), &layout.config);
    let need_root = |what: &str| -> Result<(), String> {
        if is_root() || dev_node {
            Ok(())
        } else {
            Err(format!("servers {what} changes root's records (tenant users, the wipe schedule): run it with sudo"))
        }
    };
    let server = || a.positional.get(2).cloned().ok_or("give a server: its label (node-1.k2.dev) or slot:<n>");
    let show = |v: serde_json::Value| -> Result<(), String> {
        println!("{}", serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?);
        Ok(())
    };
    let r = match a.positional.get(1).map(String::as_str) {
        Some("list") | None => {
            let file = servers::list_file(&ctx);
            let status = k2_node::status::read(&layout.status()).ok().map(|mut s| {
                servers::fill_sas(&layout, &mut s.servers);
                s
            });
            if a.has("--json") {
                return show(serde_json::json!({"file": file, "node": status.map(|s| s.servers)}));
            }
            let lines = file.get("servers").and_then(|v| v.as_array()).cloned().unwrap_or_default();
            if lines.is_empty() {
                println!("Solo: this node serves only its owner server (no servers.toml).");
                return Ok(());
            }
            for l in lines {
                let slot = l["slot"].as_u64().unwrap_or(0);
                let node_line = status.as_ref().and_then(|s| s.servers.iter().find(|x| x.slot as u64 == slot).cloned());
                match node_line {
                    Some(n) => println!("{}", server_line(&n)),
                    None => println!("server slot {slot}: {}  {} ({}){}", l["label"].as_str().unwrap_or(""), l["state"].as_str().unwrap_or(""), l["trust"].as_str().unwrap_or(""), if slot == 0 { " · owner" } else { "" }),
                }
            }
            if let Some(e) = file.get("error").and_then(|v| v.as_str()) {
                println!("servers.toml: {e}");
            }
            return Ok(());
        }
        Some("add") => {
            // The code first (it may come on stdin), so a bad one is named
            // before sudo is; it is never echoed back.
            let raw = enroll_code_arg(a, "code")?
                .ok_or("--code is required: --code - < code-file (one line on stdin), or K2_NODE_ENROLL_CODE in the environment; --code CODE.FP also works but shows in ps")?;
            let code = k2_node_proto::pairing::EnrollString::parse(&raw)
                .ok_or("--code must look like ABCDE-FGHJK.0123456789abcdef (from `k2 compute node add` on the new server)")?;
            need_root("add")?;
            let trust = share::Trust::parse(a.get("trust").unwrap_or("own")).ok_or("--trust own|team")?;
            let mut pairs = Vec::new();
            for k in LIMIT_FLAGS {
                if let Some(v) = a.get(k) {
                    pairs.push((k.to_string(), v.to_string()));
                }
            }
            // `--for none` is 0: no end date (an absent `--for` keeps the
            // trust default, 7 days for `team`).
            let for_secs = match a.get("for") {
                Some(v) => Some(parse_for(v)?.unwrap_or(0)),
                None => None,
            };
            let args = share::AddArgs {
                url: a.need("url")?.trim_end_matches('/').to_string(),
                code_binding: k2_node_proto::pairing::code_binding(&code.code),
                fp_prefix: code.controller_fp_prefix.clone(),
                trust,
                for_secs,
                limits: share_overrides(&pairs, a.has("--gate"), a.has("--exclusive"))?,
            };
            if dev_node && !is_root() {
                // A --dev test node has no wall: its other servers' jobs run
                // as you (review A L1). Own servers only, and said loudly.
                if trust == share::Trust::Team {
                    return Err("this is a --dev test node with no job wall: it never takes other people's servers (--trust team)".into());
                }
                eprintln!("WARNING: a --dev test node has no job wall: {}'s jobs run as you and can read your files. Tests only.", servers::label_of(&args.url));
            }
            if trust == share::Trust::Team {
                println!("Jobs from {} get their own user and folders here. They can't read your files or other servers' job folders. They do share this machine's kernel, CPU and disk, and they can reach the internet and any service on this machine's loopback, including servers other servers' jobs start there (and see this machine's open sockets in /proc/net). Only add people you trust.", servers::label_of(&args.url));
            }
            servers::run(&ctx, share::VERB_ADD, &serde_json::to_value(&args).map_err(|e| e.to_string())?)
        }
        Some("limits") => {
            // The add flags (`--cpus 8`) and `key=value` (`cpus=8`) both work.
            let mut pairs = limits_pairs(a)?;
            let for_secs = match a.get("for") {
                Some(v) => Some(parse_for(v)?.unwrap_or(0)),
                None => None,
            };
            // `priority=true|false` (job tiers, 0.46.5): kept in queue.toml,
            // not a share limit.
            let priority = match pairs.iter().position(|(k, _)| k.replace('-', "_") == "priority") {
                Some(i) => Some(match pairs.remove(i).1.trim() {
                    "true" | "yes" | "on" => true,
                    "false" | "no" | "off" => false,
                    v => return Err(format!("priority: {v:?} is true or false")),
                }),
                None => None,
            };
            let args = share::LimitsArgs {
                server: server()?,
                set: share_overrides(&pairs, a.has("--gate"), a.has("--exclusive"))?,
                for_secs,
                priority,
            };
            servers::run(&ctx, share::VERB_LIMITS, &serde_json::to_value(&args).map_err(|e| e.to_string())?)
        }
        Some(v @ ("pause" | "resume")) => {
            let verb = if v == "pause" { share::VERB_PAUSE } else { share::VERB_RESUME };
            servers::run(&ctx, verb, &serde_json::json!({ "server": server()? }))
        }
        // Make another of your own servers on this node its owner
        // (prd-macos-tenant-compute-v1 §6): root's executor does it, after a
        // drain, so it goes over the executor's socket (root only).
        Some("owner") => {
            if !is_root() {
                return Err("servers owner changes who has root admin here: run it with sudo".into());
            }
            let resume = a.has("--resume");
            let abort = a.has("--abort");
            if abort && (resume || a.positional.len() > 2 || a.get("fp").is_some()) {
                return Err("--abort takes no server, --fp or --resume".into());
            }
            let args = if resume || abort {
                None
            } else {
                let old = match a.get("old") {
                    Some(v) => share::OldOwner::parse(v).ok_or("--old keep|revoke")?,
                    None => share::OldOwner::Keep,
                };
                let caches = match a.get("caches") {
                    Some(v) => share::Caches::parse(v).ok_or("--caches move|wipe")?,
                    None => share::Caches::Move,
                };
                // The full key, typed by the person who read it on the new
                // owner server: never taken from this node (review F5).
                let fp = a.get("fp").ok_or(
                    "--fp is the new owner's full key fingerprint (64 hex): on the new owner server, `k2 compute nodes --json` shows it as controllerFp",
                )?;
                let o = share::OwnerArgs { server: server()?, fp: Some(fp.to_string()), old, caches, now: a.has("--now") };
                share::check_verb_args(share::VERB_OWNER, &serde_json::to_value(&o).map_err(|e| e.to_string())?)?;
                Some(o)
            };
            let socket = a.get("socket").map(PathBuf::from).unwrap_or_else(acfg::default_socket);
            let req = k2_node::admin::exec::LocalRequest::OwnerChange { args, resume, abort, by: who(a) };
            let r = match k2_node::admin::server::request(&socket, &req, None, std::time::Duration::from_secs(60)) {
                Ok(k2_node::admin::exec::LocalResponse::Result(r)) => r,
                Ok(other) => return Err(format!("unexpected answer from the executor: {other:?}")),
                Err(e) => return Err(format!("the executor didn't answer ({}): {}", e.code, e.message)),
            };
            if r.state != "done" {
                return Err(format!("{}: {}", r.code.as_deref().unwrap_or("refused"), r.message.as_deref().unwrap_or("")));
            }
            if abort {
                let v = &r.result["result"];
                println!(
                    "Owner change {} aborted at its {} step: {} doesn't become the owner and control is back to what it was.",
                    v["id"].as_str().unwrap_or("?"),
                    v["phase"].as_str().unwrap_or("?"),
                    v["to"].as_str().unwrap_or("the new server"),
                );
            } else if !resume {
                let v = &r.result;
                println!(
                    "{} (key {}) becomes this node's owner after the drain ({} job(s) running; up to 30 min{}). The old owner {}: {}. Caches: {}.",
                    v["server"].as_str().unwrap_or("?"),
                    v["fp"].as_str().map(|f| &f[..16.min(f.len())]).unwrap_or("?"),
                    v["running"].as_u64().unwrap_or(0),
                    if a.has("--now") { "; --now stops them" } else { "" },
                    v["from"].as_str().unwrap_or("?"),
                    if v["old"] == "revoke" { "leaves (revoked, wiped)" } else { "stays as one of your servers" },
                    v["caches"].as_str().unwrap_or("move"),
                );
                println!("Follow it: sudo k2-node admin audit (owner_change), then k2-node servers list.");
            }
            return show(r.result);
        }
        Some("revoke") => {
            need_root("revoke")?;
            let args = share::RevokeArgs { server: server()?, now: a.has("--now"), wipe: a.has("--wipe") };
            servers::run(&ctx, share::VERB_REVOKE, &serde_json::to_value(&args).map_err(|e| e.to_string())?)
        }
        // What the executor does every 30 s on its own (promote confirmed
        // adds, drop expired pending lines, wipe due slots), now.
        Some("prune") => {
            need_root("prune")?;
            servers::prune(&ctx)
        }
        // The owner's optional cap on servers (0.46.20, §9): `max <N|none>`.
        Some("max") => {
            need_root("max")?;
            let n = a.positional.get(2).map(String::as_str).ok_or("give the cap: servers max <1-8|none>")?;
            let max = match n {
                "none" => None,
                x => Some(x.parse::<u8>().map_err(|_| "servers max takes 1-8 or none".to_string())?),
            };
            servers::run_assign_verb(&ctx, k2_node_proto::assign::VERB_MAX, &serde_json::json!({ "max": max }))
        }
        Some(o) => return Err(format!("servers {o:?}: use list, add, limits, pause, resume, revoke, prune, max")),
    };
    match r {
        Ok(v) => {
            if a.has("--json") {
                return show(v);
            }
            let label = v.get("label").and_then(|x| x.as_str()).unwrap_or("");
            match a.positional.get(1).map(String::as_str) {
                Some("add") => println!(
                    "Added {label} (slot {}, pending). The node enrols with it now; `k2-node servers` shows the SAS to read to its owner within 10 minutes.",
                    v["slot"]
                ),
                Some("revoke") => println!(
                    "Revoked {label}: it can't add work and its queued jobs are cancelled; {}, and its session stays open only until they have reported, then ends. The slot is wiped {}.",
                    if v["now"] == true { "its running jobs stop now" } else { "its running jobs finish" },
                    if v["wiped"].as_array().is_some_and(|w| !w.is_empty()) { "now" } else { "in 24 h" }
                ),
                _ => println!("{label}: {}", serde_json::to_string(&v).map_err(|e| e.to_string())?),
            }
            Ok(())
        }
        Err(r) => Err(format!("{}: {}", r.code, r.message)),
    }
}

/// A test-only node clock offset in seconds (S5 expiry and skew scenarios).
const FAKE_CLOCK_ENV: &str = "K2_NODE_FAKE_CLOCK_OFFSET";

/// The fake clock offset to use, if any. Honoured only on a `--dev` node
/// started with the explicit `--allow-fake-clock` switch: a real node (never
/// `--dev`) ignores the variable entirely, whatever its environment says.
/// With the switch, a malformed value is an error, never a silent zero.
fn fake_clock_offset(env: Option<&str>, dev: bool, allow: bool) -> Result<Option<i64>, String> {
    if allow && !dev {
        return Err("--allow-fake-clock is for --dev test nodes only".into());
    }
    if !allow {
        return Ok(None);
    }
    match env {
        None => Ok(None),
        Some(v) => {
            let v = v.trim().trim_start_matches('+');
            let n: i64 = v.parse().map_err(|_| format!("{FAKE_CLOCK_ENV}={v:?}: a whole number of seconds, e.g. +600"))?;
            if n.abs() > 366 * 24 * 3600 {
                return Err(format!("{FAKE_CLOCK_ENV}: at most a year either way"));
            }
            Ok(Some(n))
        }
    }
}

/// The system clock moved by a fixed offset (test nodes only).
struct OffsetClock {
    inner: k2_node::ledger::SystemClock,
    offset: i64,
}

impl k2_node::ledger::Clock for OffsetClock {
    fn now(&self) -> i64 {
        self.inner.now() + self.offset
    }
    fn boot_id(&self) -> String {
        self.inner.boot_id()
    }
}

fn cmd_control(a: &Args, c: Control) -> Result<(), String> {
    let layout = a.layout();
    // An owner change holds control at `draining` until it's done: nothing
    // may start, and its drain record puts control back afterwards.
    if k2_node::admin::owner::change_in_progress(&layout.config) {
        return Err("an owner change is under way on this node (owner_change_in_progress): control stays draining until it finishes; \
                    see sudo k2-node admin audit, or end it with sudo k2-node servers owner --resume / --abort"
            .into());
    }
    config::write_control(&layout.control(), c, &who(a), k2_node::util::now())?;
    println!("{} — k2-node picks it up within a few seconds{}", c.as_str(), if c == Control::Stopped { "; running jobs are stopped" } else { "" });
    Ok(())
}

/// `gc`: ask the running node to free disk (it knows which jobs run and
/// which warm slots are busy), then wait for its answer.
async fn cmd_gc(a: &Args) -> Result<(), String> {
    use k2_node::admin::housekeeping as hk;
    let layout = a.layout();
    let older_days = match a.get("older-days") {
        Some(v) => v.parse::<i64>().ok().filter(|d| *d >= 0).ok_or_else(|| format!("--older-days {v:?}: a whole number, 0 or more"))?,
        None => 0,
    };
    let r = hk::GcRequest {
        id: format!("cli-{}", k2_node_proto::crypto::random_id()?),
        older_days,
        toolchains: a.has("--toolchains"),
        requested_by: Some(who(a)),
        requested_at: Some(k2_node::util::now()),
    };
    hk::write_gc_request(&layout, &r)?;
    if a.has("--no-wait") {
        println!("Asked the node to free disk (request {}). Result: {}", r.id, hk::gc_result_path(&layout).display());
        return Ok(());
    }
    println!("Asked the node to free disk (request {}); waiting for it…", r.id);
    let t0 = std::time::Instant::now();
    loop {
        if let Some(o) = hk::read_gc_result(&layout).filter(|o| o.id == r.id) {
            if !o.ok {
                return Err(format!("gc: {}", o.message.unwrap_or_default()));
            }
            let v = o.result.unwrap_or_default();
            let n = |k: &str| v.get(k).and_then(|x| x.as_u64()).unwrap_or(0);
            println!("freed {:.1} GB: {} job folder(s), {} warm cache(s), {} download cache(s)", n("freed_bytes") as f64 / (1u64 << 30) as f64, n("job_dirs"), n("slots"), n("caches"));
            return Ok(());
        }
        if t0.elapsed() > std::time::Duration::from_secs(1800) {
            return Err(format!("no answer in 30 minutes: is k2-node running? (k2-node status). The result lands in {}", hk::gc_result_path(&layout).display()));
        }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
}

fn cmd_policy(a: &Args) -> Result<(), String> {
    let layout = a.layout();
    let facts = k2_node::node::machine_facts(&layout);
    match a.positional.get(1).map(|s| s.as_str()) {
        Some("show") | None => {
            let f = config::read_policy_file(&layout.policy())?;
            let p = config::Policy::resolve(&f, &facts)?;
            println!("{}", serde_json::to_string_pretty(&p).map_err(|e| e.to_string())?);
            Ok(())
        }
        Some("set") => {
            let mut pairs = Vec::new();
            for kv in &a.positional[2..] {
                let (k, v) = kv.split_once('=').ok_or_else(|| format!("{kv:?}: use key=value"))?;
                pairs.push((k.trim().to_string(), v.trim().to_string()));
            }
            if pairs.is_empty() {
                return Err("policy set needs key=value pairs".into());
            }
            let p = config::set_policy(&layout.policy(), &pairs, &facts)?;
            println!("{}", serde_json::to_string_pretty(&p).map_err(|e| e.to_string())?);
            Ok(())
        }
        Some(o) => Err(format!("policy {o:?}: use show or set")),
    }
}

/// Installer helper: exit 1 when `<dir>/.k2` holds K2 daemon files (CN25).
fn cmd_check_home(a: &Args) -> Result<(), String> {
    let dir = a.positional.get(1).ok_or("check-home <home dir>")?;
    let found = k2_node::paths::k2_files_in(std::path::Path::new(dir));
    if found.is_empty() {
        Ok(())
    } else {
        Err(format!("{dir} belongs to a user who runs {PRODUCT_NAME} ({}); a compute node needs its own user", found.join(", ")))
    }
}

fn cmd_request(a: &Args) -> Result<(), String> {
    let mut labels = BTreeMap::new();
    for l in a.flags.get("label").cloned().unwrap_or_default() {
        let (k, v) = l.split_once('=').ok_or_else(|| format!("--label {l:?}: use key=value"))?;
        labels.insert(k.to_string(), v.to_string());
    }
    let r = k2_node::request::Request {
        id: format!("cli-{}", k2_node_proto::crypto::random_id()?),
        controller: a.need("controller")?.to_string(),
        enroll: if a.get("ticket").is_some() { a.get("enroll").map(str::to_string) } else { enroll_code_arg(a, "enroll")? },
        ticket: a.get("ticket").map(str::to_string),
        name: a.need("name")?.to_string(),
        labels,
        requested_by: Some(who(a)),
        requested_at: Some(k2_node::util::now()),
    };
    let layout = a.layout();
    k2_node::request::write_request(&layout, &r)?;
    println!("Asked the node to enroll as {} (request {}). Watch: k2-node status", r.name, r.id);
    Ok(())
}

/// `tools install|list` (as the node user; never root: installs land in
/// the node home and must stay owned by it).
async fn cmd_tools(a: &Args) -> Result<(), String> {
    let layout = a.layout();
    let base = vec![
        ("PATH".to_string(), k2_node::util::base_path(&layout.home)),
        ("HOME".to_string(), layout.git_home().display().to_string()),
        ("LANG".to_string(), "C".to_string()),
    ];
    let tc = k2_node::toolchain::Toolchains::new(&layout.home, base);
    match a.positional.get(1).map(String::as_str) {
        Some("list") | None => {
            let t = tc.installed_tools();
            if a.has("--json") {
                println!("{}", serde_json::to_string_pretty(&t).map_err(|e| e.to_string())?);
            } else if t.is_empty() {
                println!("(no toolchains installed in {} yet)", tc.root.display());
            } else {
                for (k, v) in t {
                    println!("{k:<18} {v}");
                }
            }
            Ok(())
        }
        Some("install") => {
            if is_root() {
                return Err("install toolchains as the node user, not root: sudo -u k2node k2-node tools install … (macOS: sudo -u _k2node …)".into());
            }
            let mut toks: Vec<String> = a.positional[2..].to_vec();
            if a.has("--nextest") {
                toks.push("cargo-nextest".into());
            }
            if toks.is_empty() {
                return Err("tools install <need>…  e.g. node@22 python@3.12 rust@stable cargo-nextest sys:pkg-config".into());
            }
            let needs = k2_node_proto::needs::parse_all(&toks)?;
            layout.ensure()?;
            let r = tc
                .resolve(&needs, &[], None, &mut |m: &str| println!("{m}"))
                .await
                .map_err(|(code, d)| format!("{code}: {d}"))?;
            for n in &r.notes {
                println!("{n}");
            }
            println!("ready: {} (k2-node re-probes tools within 10 minutes)", toks.join(" "));
            Ok(())
        }
        Some(o) => Err(format!("tools {o:?}: use install or list")),
    }
}

fn cmd_packages(a: &Args) -> Result<(), String> {
    let names: Vec<String> = a.positional.iter().skip(2).cloned().collect();
    match a.positional.get(1).map(String::as_str) {
        Some("list") | None => {
            let l = k2_node::packages::read_approved(std::path::Path::new(k2_node::packages::APPROVED_FILE))?;
            let m = k2_node::packages::detect().map(|m| m.name()).unwrap_or("none");
            println!("host: {}", k2_node::sysinfo::host_facts(None).line());
            let pf = k2_node::packages::read_policy(std::path::Path::new(k2_node::packages::POLICY_FILE))?;
            println!("policy own: {}", pf.own.clone().unwrap_or_default().summary());
            for (label, line) in &pf.servers {
                println!("policy {label}: {}", line.policy.summary());
            }
            let unit = k2_node::packages::installer_present();
            println!(
                "package manager: {m}; installer: {}",
                if unit { k2_node::packages::PATH_UNIT } else { "none (jobs can't install packages; re-run sudo k2-node setup)" }
            );
            if l.is_empty() {
                println!("approved: (none)");
            }
            for p in l {
                let ok = k2_node::packages::installed(k2_node::sysinfo::os_label(), &p);
                println!("approved: {p}{}", if ok { " (installed)" } else { "" });
            }
            Ok(())
        }
        Some("allow") => {
            let l = k2_node::packages::cmd_edit(&names, true)?;
            println!("approved: {}", l.join(" "));
            Ok(())
        }
        Some("disallow") => {
            let l = k2_node::packages::cmd_edit(&names, false)?;
            println!("approved: {}", if l.is_empty() { "(none)".to_string() } else { l.join(" ") });
            Ok(())
        }
        Some("install") => k2_node::packages::cmd_install(&names),
        Some("policy") => cmd_packages_policy(&names),
        Some("serve") => k2_node::packages::cmd_serve(&a.layout().home),
        Some(o) => Err(format!("packages {o:?}: use list, allow, disallow, install, policy")),
    }
}

/// `k2-node packages policy <own|server> key=value…` at the machine (root):
/// narrowing or widening, both the owner's.
fn cmd_packages_policy(names: &[String]) -> Result<(), String> {
    let server = names.first().ok_or("packages policy <own|server> [level=…] [profiles=a,b] [max_install_mb=N]")?.clone();
    let mut args = serde_json::json!({"server": server});
    for kv in names.iter().skip(1) {
        let (k, v) = kv.split_once('=').ok_or_else(|| format!("{kv:?}: use key=value"))?;
        match k {
            "level" => args["level"] = serde_json::json!(v),
            "profiles" => args["profiles"] = serde_json::json!(v.split(',').map(str::trim).filter(|x| !x.is_empty()).collect::<Vec<_>>()),
            "max_install_mb" => args["max_install_mb"] = serde_json::json!(v.parse::<u64>().map_err(|_| "max_install_mb is a whole number")?),
            _ => return Err(format!("{k}: level, profiles or max_install_mb")),
        }
    }
    let a = k2_node_proto::pkgpolicy::check_policy_args(&args)?;
    if !k2_node::packages::is_root() {
        return Err("run as root: sudo k2-node packages policy …".into());
    }
    let path = std::path::Path::new(k2_node::packages::POLICY_FILE);
    let mut f = k2_node::packages::read_policy(path)?;
    if a.server == "own" {
        f.own = Some(a.apply(&f.own.clone().unwrap_or_default()));
    } else {
        let fp = match f.servers.get(&a.server) {
            Some(l) => l.fp.clone(),
            None => k2_node::admin::servers::read_file(std::path::Path::new(k2_node::paths::DEFAULT_CONFIG_DIR))?
                .map(|sf| sf.servers)
                .unwrap_or_default()
                .into_iter()
                .find(|e| e.label == a.server && e.slot != 0)
                .map(|e| e.fp_prefix)
                .ok_or_else(|| format!("no server {:?} on this node (own, or a label from k2-node servers list)", a.server))?,
        };
        let cur = f.servers.get(&a.server).map(|l| l.policy.clone()).unwrap_or_default();
        f.servers.insert(a.server.clone(), k2_node_proto::pkgpolicy::ServerLine { fp, policy: a.apply(&cur) });
    }
    k2_node::packages::write_policy(path, &f, true)?;
    let shown = if a.server == "own" { f.own.clone().unwrap_or_default() } else { f.servers[&a.server].policy.clone() };
    println!("policy {}: {}", a.server, shown.summary());
    Ok(())
}

fn cmd_install_files(a: &Args) -> Result<(), String> {
    let p = k2_node::install::InstallParams {
        binary: a.need("binary")?,
        home: a.need("home")?,
        config: a.need("config-dir")?,
        user: a.need("user")?,
        group: a.need("group")?,
    };
    let out = PathBuf::from(a.need("out")?);
    for n in k2_node::install::write_files(a.need("os")?, &p, &out)? {
        println!("{}", out.join(n).display());
    }
    Ok(())
}

fn cmd_admin(a: &Args) -> Result<(), String> {
    use k2_node::admin::{cli, config as acfg, exec::ExecPaths, units::AdminUnitParams};
    use k2_node_proto::admin::Level;
    let config_dir = a.get("config-dir").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(DEFAULT_CONFIG_DIR));
    let home = a.get("home").map(PathBuf::from).unwrap_or_else(default_home);
    let state = a.get("state-dir").map(PathBuf::from).unwrap_or_else(acfg::default_state_dir);
    let socket = a.get("socket").map(PathBuf::from).unwrap_or_else(acfg::default_socket);
    let level_arg = |s: Option<&String>| -> Result<Level, String> {
        let s = s.ok_or("give a level: off, policy or full")?;
        Level::parse(s).ok_or_else(|| format!("{s:?}: use off, policy or full"))
    };
    match a.positional.get(1).map(String::as_str) {
        Some("serve") => {
            let binary = PathBuf::from(a.need("binary")?);
            cli::serve(ExecPaths { config_dir, state_dir: state, home, binary }, &socket)
        }
        Some("init") => {
            let level = match a.get("level") {
                Some(l) => Some(Level::parse(l).ok_or_else(|| format!("--level {l:?}: use off, policy or full"))?),
                None => None,
            };
            println!("{}", cli::init(&config_dir, &home, level, a.get("auto-update"))?);
            Ok(())
        }
        Some("pin") => {
            println!("{}", cli::pin(&config_dir, &home)?);
            Ok(())
        }
        Some("level") => {
            println!("{}", cli::level(&config_dir, level_arg(a.positional.get(2))?)?);
            Ok(())
        }
        Some("audit") => {
            let tail = a.get("tail").map(|t| t.parse::<usize>().map_err(|_| "--tail N")).transpose()?.unwrap_or(50);
            cli::audit(&state, tail, a.has("--json"))
        }
        Some("status") => cli::status(&socket),
        Some("install-files") => {
            let gid = a.get("group").unwrap_or("k2node").to_string();
            let vm_data_dir = a.get("vm-data-dir");
            if let Some(d) = vm_data_dir {
                k2_node::admin::units::check_vm_data_dir(d)?;
            }
            let p = AdminUnitParams {
                binary: a.need("binary")?,
                home: a.need("home")?,
                config: a.need("config-dir")?,
                state: a.need("state-dir")?,
                socket: a.need("socket")?,
                group: &gid,
                vm_data_dir,
            };
            for f in cli::install_files(a.need("os")?, &p, std::path::Path::new(a.need("out")?))? {
                println!("{}", f.display());
            }
            Ok(())
        }
        Some("job-user") => {
            if !is_root() {
                return Err("admin job-user writes /etc/k2-node/jobs.toml: run it with sudo".into());
            }
            let name = a.positional.get(2).ok_or("admin job-user <name> (k2job)")?;
            let node_user = acfg::read(&config_dir.join(acfg::ADMIN_FILE))
                .ok()
                .flatten()
                .map(|c| c.node_user)
                .unwrap_or_else(|| acfg::default_node_user().to_string());
            println!("{}", k2_node::admin::jobs::write_jobs_file(&config_dir, name, &node_user)?);
            Ok(())
        }
        Some("homes") => cmd_homes(a),
        // CI on compute (0.46.10 preview, off by default): the machine
        // owner's opt-ins in admin.toml.
        Some(v @ ("job-uid" | "lane-secrets")) => {
            let on = match a.positional.get(2).map(String::as_str) {
                Some("on") => true,
                Some("off") => false,
                _ => return Err(format!("admin {v} on|off")),
            };
            println!("{}", cli::ci_opt_in(&config_dir, if v == "job-uid" { "job_uid_pool" } else { "lane_secrets" }, on)?);
            Ok(())
        }
        // GPU jobs (0.46.11): the machine owner's switch, gpu.toml.
        Some("gpu") => cmd_admin_gpu(a, &config_dir, &state, &home),
        // Cache generations (prd-compute-blacksmith-class-v1 §4.1, off by
        // default): the machine owner's switch, its own file.
        Some("cache-gens") => {
            let on = match a.positional.get(2).map(String::as_str) {
                Some("on") => true,
                Some("off") => false,
                _ => return Err("admin cache-gens on|off".into()),
            };
            println!("{}", cli::cache_gens(&config_dir, &home, on, a.has("--allow-copy"))?);
            Ok(())
        }
        Some(o) => Err(format!("admin {o:?}: use level, pin, audit, status, serve, job-user, homes, job-uid, lane-secrets, gpu, cache-gens")),
        None => Err("admin: use level, pin, audit, status, serve, job-user, homes, job-uid, lane-secrets, gpu, cache-gens".into()),
    }
}

/// `admin gpu on|off|status` (GPU jobs, 0.46.11): `on` and `off` write
/// root's `gpu.toml` (root only); `on` then runs the GPU self-test as the
/// executor would (a throwaway unit as the job user).
fn cmd_admin_gpu(a: &Args, config_dir: &std::path::Path, state: &std::path::Path, home: &std::path::Path) -> Result<(), String> {
    use k2_node::admin::gpu;
    let sys = std::path::Path::new(k2_node::gpu::SYS);
    let servers: Vec<String> = a.flags.get("server").cloned().unwrap_or_default();
    match a.positional.get(2).map(String::as_str) {
        Some("on") => {
            if !is_root() {
                return Err("admin gpu on writes /etc/k2-node/gpu.toml: run it with sudo".into());
            }
            if !cfg!(target_os = "linux") {
                return Err("GPU jobs are Linux only (they need the job wall's systemd units)".into());
            }
            let exe = std::env::current_exe().map_err(|e| format!("this binary: {e}"))?;
            let exec = k2_node::admin::exec::Executor::new(
                k2_node::admin::exec::ExecPaths { config_dir: config_dir.to_path_buf(), state_dir: state.to_path_buf(), home: home.to_path_buf(), binary: exe },
                std::sync::Arc::new(k2_node::admin::exec::SystemPlatform),
            );
            println!("{}", gpu::cli_on(config_dir, state, sys, a.get("device"), &servers, Some(&exec))?);
            Ok(())
        }
        Some("off") => {
            if !is_root() {
                return Err("admin gpu off writes /etc/k2-node/gpu.toml: run it with sudo".into());
            }
            if servers.len() > 1 {
                return Err("admin gpu off takes one --server at a time".into());
            }
            println!("{}", gpu::cli_off(config_dir, state, a.get("device"), servers.first().map(String::as_str))?);
            Ok(())
        }
        Some("status") => {
            println!("{}", gpu::cli_status(config_dir, sys, state, a.has("--json"))?);
            Ok(())
        }
        // GPU jobs S6: what the executor's `gpu_usage` reads for a unit (its
        // processes' DRM fdinfo), for the owner's own checks. Read only.
        Some("usage") => {
            if !is_root() {
                return Err("admin gpu usage reads other users' /proc/<pid>/fdinfo: run it with sudo".into());
            }
            let unit = a.get("unit").ok_or("admin gpu usage --unit <name>.service")?;
            if !unit.ends_with(".service") || !unit.chars().all(|c| c.is_ascii_alphanumeric() || "-_.@".contains(c)) {
                return Err("--unit is a systemd service name (k2job-….service)".into());
            }
            let u = gpu::unit_gpu_usage(unit)?;
            if a.has("--json") {
                println!("{}", serde_json::to_string(&u).map_err(|e| e.to_string())?);
            } else {
                println!(
                    "{unit}: {} bytes of GPU memory (VRAM {}, GTT {}) in {} DRM client(s) of {} process(es)",
                    u.bytes, u.vram_bytes, u.gtt_bytes, u.clients, u.pids
                );
            }
            Ok(())
        }
        _ => Err("admin gpu on [--device <pci>|all] [--server <server>]... | off [--device <pci>] [--server <server>] | status [--json] | usage --unit <unit> [--json]".into()),
    }
}

/// `admin homes [--fix [--yes]] [--json]`: the open home folders, and the
/// owner's fix (never silent: --fix, then a yes at a terminal or --yes).
fn cmd_homes(a: &Args) -> Result<(), String> {
    let root = k2_node::wall::homes_root();
    let open = k2_node::wall::open_homes_in(root);
    if a.has("--json") && !a.has("--fix") {
        let v: Vec<_> = open.iter().map(|(p, m)| serde_json::json!({"home": p, "mode": format!("{m:o}")})).collect();
        println!("{}", serde_json::Value::Array(v));
        return Ok(());
    }
    if open.is_empty() {
        println!("Every home folder under {} is private.", root.display());
        return Ok(());
    }
    println!("Home folders under {} that other users can read or enter:", root.display());
    for (p, m) in &open {
        println!("  {} (mode {m:o})", p.display());
    }
    if !a.has("--fix") {
        println!("Jobs behind the job wall can't read them, but other local users (and jobs on an older k2-node) can.");
        println!("Fix (owner only): sudo k2-node admin homes --fix");
        return Ok(());
    }
    if !is_root() {
        return Err("--fix changes other people's folders: run it with sudo".into());
    }
    if !a.has("--yes") {
        use std::io::{BufRead, IsTerminal, Write};
        if !std::io::stdin().is_terminal() {
            return Err("not a terminal: pass --yes to make these private".into());
        }
        print!("Make them private (chmod 700: only the owner)? [y/N] ");
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line).map_err(|e| e.to_string())?;
        if !matches!(line.trim(), "y" | "Y" | "yes") {
            println!("Left as they are.");
            return Ok(());
        }
    }
    for (p, _) in &open {
        match k2_node::wall::make_private(root, p) {
            Ok((was, now)) => println!("  {}: {was:o} → {now:o}", p.display()),
            Err(e) => eprintln!("  {}: {e}", p.display()),
        }
    }
    Ok(())
}

/// `k2-node`: `job-hold` runs before any thread exists (it forks; the
/// holder must never be a fork of a threaded runtime, §5.2); everything
/// else in the tokio runtime.
pub fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    if raw.first().map(String::as_str) == Some("job-hold") {
        let Some(dir) = raw.get(1) else {
            eprintln!("k2-node job-hold <dir>");
            return ExitCode::from(2);
        };
        return ExitCode::from(k2_node::hold::main(std::path::Path::new(dir)) as u8);
    }
    // The Linux job unit's shim (runs as the job user): exec, or run the
    // command as its child and record its exit (`rc_file`), then end the
    // same way. Before any thread exists, like the holder (it forks).
    // The per-VM frame worker (pool microVMs): root's k2vmw unit starts it
    // as `vm-worker <uid> <gid>` after setpriv drops to those ids, with the
    // guest's stream on fd 0 and the node's channel on fd 1. It checks all
    // of that and sandboxes itself before it reads a byte.
    if raw.first().map(String::as_str) == Some("vm-worker") {
        #[cfg(target_os = "linux")]
        k2_node::vmworker::worker_main();
        #[cfg(not(target_os = "linux"))]
        {
            eprintln!("k2-node vm-worker: Linux only");
            return ExitCode::from(k2_node::vmworker::EXIT_SETUP);
        }
    }
    if raw.first().map(String::as_str) == Some("job-exec") {
        let Some(spec) = raw.get(1) else {
            eprintln!("k2-node job-exec <spec>");
            return ExitCode::from(2);
        };
        match k2_node::wall::job_exec(std::path::Path::new(spec)) {
            k2_node::wall::ShimEnd::Failed(e) => {
                eprintln!("{e}");
                return ExitCode::from(127);
            }
            k2_node::wall::ShimEnd::Gone(e) => {
                eprintln!("{e}");
                return ExitCode::from(k2_node::wall::SPEC_GONE_EXIT);
            }
            k2_node::wall::ShimEnd::NoLoopback(e) => {
                eprintln!("{e}");
                return ExitCode::from(k2_node::wall::LOOPBACK_EXIT);
            }
            k2_node::wall::ShimEnd::NoSyscallWall(e) => {
                eprintln!("{e}");
                return ExitCode::from(k2_node::jobsec::WALL_EXIT);
            }
            k2_node::wall::ShimEnd::Ended { exit, rc_error } => {
                if let Some(e) = rc_error {
                    eprintln!("k2-node job-exec: couldn't record the exit: {e}");
                }
                k2_node::wall::exit_like(&exit);
            }
        }
    }
    // A Mac no-lan job's egress proxy: forks like the holder, then its own
    // small runtime (prd-compute-mac-no-lan-v1 §5.2).
    if raw.first().map(String::as_str) == Some("job-egress") {
        let Some(dir) = raw.get(1) else {
            eprintln!("k2-node job-egress <dir>");
            return ExitCode::from(2);
        };
        return ExitCode::from(k2_node::egress::proc::main(std::path::Path::new(dir)) as u8);
    }
    // The Simulator service (iPhones on a Mac node): plain threads, no runtime.
    if raw.first().map(String::as_str) == Some("simhost") {
        let r = parse(&raw).and_then(|a| {
            let get = |k: &str| a.get(k).map(str::to_string);
            k2_node::sim::cli::run(&a.positional, &get, false, std::path::Path::new(DEFAULT_CONFIG_DIR))
        });
        if let Err(e) = r {
            eprintln!("k2-node simhost: {e}");
            return ExitCode::from(1);
        }
        return ExitCode::SUCCESS;
    }
    match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(rt) => rt.block_on(main_async(raw)),
        Err(e) => {
            eprintln!("k2-node: runtime: {e}");
            ExitCode::from(1)
        }
    }
}

async fn main_async(raw: Vec<String>) -> ExitCode {
    let a = match parse(&raw) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("k2-node: {}\n\n{}", shown(&e), usage());
            return ExitCode::from(2);
        }
    };
    if a.has("-h") || a.has("--help") {
        println!("{}", usage());
        return ExitCode::SUCCESS;
    }
    let r = match a.positional.first().map(|s| s.as_str()) {
        Some("run") => cmd_run(&a).await,
        Some("enroll") => cmd_enroll(&a).await,
        Some("status") => cmd_status(&a),
        Some("pause") => cmd_control(&a, if a.has("--now") { Control::Stopped } else { Control::Paused }),
        Some("drain") => cmd_control(&a, Control::Draining),
        Some("resume") => cmd_control(&a, Control::Active),
        Some("policy") => cmd_policy(&a),
        Some("gc") => cmd_gc(&a).await,
        Some("servers") => cmd_servers(&a),
        Some("sim") => {
            let get = |k: &str| a.get(k).map(str::to_string);
            let cfg = a.get("config-dir").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(DEFAULT_CONFIG_DIR));
            k2_node::sim::cli::run(&a.positional, &get, a.has("--json"), &cfg)
        }
        Some("install-files") => cmd_install_files(&a),
        Some("request") => cmd_request(&a),
        Some("tools") => cmd_tools(&a).await,
        Some("packages") => cmd_packages(&a),
        Some("setup") | Some("uninstall") => {
            let kind = if a.positional[0] == "setup" { k2_node::setup::Kind::Install } else { k2_node::setup::Kind::Uninstall };
            // Pass the original argv through untouched (after the verb).
            let rest: Vec<String> = raw.iter().skip_while(|x| *x != &a.positional[0]).skip(1).cloned().collect();
            match k2_node::setup::run(kind, &rest) {
                Ok(0) => Ok(()),
                Ok(code) => return ExitCode::from(code.clamp(1, 255) as u8),
                Err(e) => Err(e),
            }
        }
        Some("check-home") => cmd_check_home(&a),
        Some("admin") => cmd_admin(&a),
        Some("wall-probe") => {
            let list = |k: &str| a.flags.get(k).cloned().unwrap_or_default();
            let mut v = k2_node::wall::probe(&list("read"), &list("list"), &list("connect"));
            // 0.46.18: one syscall each (`ok` or its errno), for the job
            // syscall wall's tests.
            let sys: serde_json::Map<String, serde_json::Value> = list("syscall")
                .into_iter()
                .map(|n| {
                    let r = k2_node::jobsec::syscall_probe(&n);
                    (n, r.into())
                })
                .collect();
            if !sys.is_empty() {
                v["syscall"] = serde_json::Value::Object(sys);
            }
            println!("{v}");
            Ok(())
        }
        Some("version") => {
            println!("k2-node {NODE_VERSION} (protocol {})", k2_node_proto::PROTOCOL);
            let _ = k2_node::build_marker();
            Ok(())
        }
        _ => {
            eprintln!("{}", usage());
            return ExitCode::from(2);
        }
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("k2-node: {}", shown(&e));
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use k2_node::ledger::Clock;

    /// k2-node's help and messages follow the brand (white-label 0.46.20):
    /// in our default brand they are the text as written, byte for byte
    /// (scripts/gen-cli-explorer-catalog.mjs reads USAGE as written); in a
    /// brand that isn't ours the product, the command and the example
    /// hosts are its own.
    #[test]
    fn the_help_and_messages_are_this_brands() {
        let msg = "Confirm it on the controller: k2 compute node confirm n1 ABCD (own K2, e.g. node-1.k2.dev)";
        if k2_brand::IS_OURS && k2_brand::CLI_NAME == "k2" {
            assert_eq!(usage(), USAGE);
            assert_eq!(branded(msg), msg);
            return;
        }
        let u = usage();
        assert!(u.starts_with(&format!("k2-node — {} compute node runtime", k2_brand::PRODUCT_NAME)), "{u}");
        assert!(u.contains(&format!("`{} compute`", k2_brand::CLI_NAME)), "{u}");
        assert!(!u.contains("k2.dev"), "{u}");
        let m = branded(msg);
        assert!(m.contains(&format!("{} compute node confirm", k2_brand::CLI_NAME)), "{m}");
        assert!(!m.contains("k2.dev"), "{m}");
    }

    /// A server's label is data, kept as it is in every brand; the words
    /// around it are this build's (0.47.0 final run: a K5 build said
    /// zoe.k5.dev for a server named zoe.k2.dev).
    #[test]
    fn an_error_naming_a_server_keeps_its_label() {
        let e = branded_with("this node also serves {others}: k2 compute node servers n1", &[("others", "zoe.k2.dev, ann.k5.dev")]);
        let s = shown(&e);
        assert!(s.starts_with("this node also serves zoe.k2.dev, ann.k5.dev: "), "{s}");
        assert!(s.ends_with(&format!("{} compute node servers n1", k2_brand::CLI_NAME)), "{s}");
        assert!(!s.contains(AS_IS), "{s:?}");
        let plain = "pass --enroll <code>: k2 compute node confirm n1";
        assert_eq!(shown(plain), branded(plain), "k2-node's own words go through the brand as before");
    }

    /// 2026-10-28: the enroll code from stdin (`-`), the flag, or the env.
    #[test]
    fn enroll_codes_come_from_stdin_the_flag_or_the_env() {
        let mut empty = std::io::Cursor::new(Vec::<u8>::new());
        let mut line = std::io::Cursor::new(b"  ABCDE-FGHJK.0123456789abcdef \nrest\n".to_vec());
        assert_eq!(enroll_code_from(Some("-"), None, &mut line, "code"), Ok(Some("ABCDE-FGHJK.0123456789abcdef".into())), "one line, trimmed");
        assert!(enroll_code_from(Some("-"), Some("ignored".into()), &mut empty, "code").unwrap_err().contains("stdin was empty"));
        assert_eq!(enroll_code_from(Some("X.Y"), Some("Z".into()), &mut empty, "code"), Ok(Some("X.Y".into())), "the flag wins");
        assert_eq!(enroll_code_from(None, Some(" E.F ".into()), &mut empty, "code"), Ok(Some("E.F".into())), "the env when no flag");
        assert_eq!(enroll_code_from(None, Some("  ".into()), &mut empty, "code"), Ok(None));
        assert_eq!(enroll_code_from(None, None, &mut empty, "code"), Ok(None));
        let mut huge = std::io::Cursor::new(vec![b'A'; 4096]);
        assert_eq!(enroll_code_from(Some("-"), None, &mut huge, "code").unwrap().unwrap().len(), 1024, "stdin is read up to 1 KiB");
    }

    /// A-L6: setup's switches parse anywhere on the line, last included.
    #[test]
    fn setup_switches_parse_last() {
        let argv: Vec<String> = ["setup", "--remote-admin", "policy", "--no-job-wall"].iter().map(|s| s.to_string()).collect();
        let a = parse(&argv).expect("parses");
        assert!(a.has("--no-job-wall"));
        assert_eq!(a.get("remote-admin"), Some("policy"));
        let argv: Vec<String> = ["setup", "--no-package-installs"].iter().map(|s| s.to_string()).collect();
        assert!(parse(&argv).expect("parses").has("--no-package-installs"));
    }

    /// The fake clock is a test node's alone: without the explicit switch
    /// (every real node) the variable changes nothing; the switch needs
    /// `--dev`; a bad value fails loudly.
    #[test]
    fn the_fake_clock_needs_dev_and_the_switch() {
        assert_eq!(fake_clock_offset(Some("+600"), false, false), Ok(None), "a real node ignores the variable");
        assert_eq!(fake_clock_offset(Some("+600"), true, false), Ok(None), "--dev alone isn't enough");
        assert!(fake_clock_offset(Some("+600"), false, true).is_err(), "the switch is for --dev nodes only");
        assert_eq!(fake_clock_offset(Some("+600"), true, true), Ok(Some(600)));
        assert_eq!(fake_clock_offset(Some("-30"), true, true), Ok(Some(-30)));
        assert_eq!(fake_clock_offset(None, true, true), Ok(None));
        assert!(fake_clock_offset(Some("ten minutes"), true, true).is_err());
        assert!(fake_clock_offset(Some("99999999999"), true, true).is_err());
        let c = OffsetClock { inner: k2_node::ledger::SystemClock::new(), offset: 600 };
        let real = k2_node::util::now();
        assert!((c.now() - real - 600).abs() <= 1, "offset applied");
        assert_eq!(c.boot_id(), k2_node::ledger::SystemClock::new().boot_id(), "same boot");
    }

    #[test]
    fn durations_and_sizes_parse() {
        assert_eq!(parse_for("7d"), Ok(Some(7 * 86400)));
        assert_eq!(parse_for("2h"), Ok(Some(7200)));
        assert_eq!(parse_for("none"), Ok(None));
        assert!(parse_for("soon").is_err());
        assert_eq!(parse_gb("8G"), Ok(8));
        let o = share_overrides(&[("weight".into(), "3".into()), ("max-running".into(), "2".into())], true, false).unwrap();
        // `servers limits`: the add flags and key=value give the same overrides.
        let args = |v: &[&str]| parse(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>()).unwrap();
        let flags = limits_pairs(&args(&["servers", "limits", "slot:1", "--cpus", "8", "--mem", "32G", "--disk", "120G", "--cpu-hours", "48"])).unwrap();
        let kv = limits_pairs(&args(&["servers", "limits", "slot:1", "cpus=8", "mem=32G", "disk=120G", "cpu-hours=48"])).unwrap();
        let (fo, ko) = (share_overrides(&flags, false, false).unwrap(), share_overrides(&kv, false, false).unwrap());
        assert_eq!((fo.max_cpus, fo.max_mem_gb, fo.disk_gb, fo.cpu_hours_day), (Some(8), Some(32), Some(120), Some(48)), "{flags:?}");
        assert_eq!(fo, ko, "both forms set the same limits");
        let typo = limits_pairs(&args(&["servers", "limits", "slot:1", "--cpu", "8"])).unwrap_err();
        assert!(typo.contains("unknown flag --cpu") && typo.contains("--cpus"), "{typo}");
        let typo = limits_pairs(&args(&["servers", "limits", "slot:1", "cpu=8"])).unwrap_err();
        assert!(typo.contains("unknown limit \"cpu\"") && typo.contains("--cpus"), "{typo}");
        assert_eq!((o.weight, o.max_running, o.gate), (Some(3), Some(2), Some(true)));
        assert!(share_overrides(&[("weight".into(), "x".into())], false, false).is_err());
    }
}
