//! Box prep for the App runtime (`prd-k2-app-runtime-v1` §10, S10;
//! vs-live 2 AR21/AR38/AR43/AR45): `GET /cli/app/box` (what `k2 app
//! doctor` prints) and `POST /cli/app/box/prepare` (the owner runs the
//! root helper's `apps` verbs, protocol 6, in order).
//!
//! The daemon reads what it can without root (kernel, cgroup v2, live
//! delegation, tool versions, `/etc/subuid`, reserved ports) and asks the
//! helper's `apps status` (open, read-only) for the rest (the nft table,
//! drop-ins, the configured OCI runtime). [`doctor`] is a pure function of
//! those [`Facts`], so the checks are tested off Linux.
//!
//! Dark while Apps (beta) are off (the route table is the App runtime's).
//! Agents may read the doctor (like `k2 root-helper status`) and ask for a
//! dry run of prepare; only the owner prepares a box.

use serde_json::{json, Value as J};

use k2_root_proto::apps::{OciRuntime, DB_PORTS, GATEWAY_PORTS, PODMAN_MIN_MAJOR, PROXY_PORTS};
use k2_root_proto::version::APPS_MIN_PROTOCOL;

use super::routes::{need_credential, no, Refusal, R};
use crate::compute_routes::Who;
use crate::root_helper::{self, Kind, RootHelperState};
use k2_core::connect_users::Role;
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use k2_core::{cli_name, product_name};

/// Everything the doctor looks at.
#[derive(Debug, Clone, Default)]
pub struct Facts {
    pub linux: bool,
    /// Apps (beta) on (`deploy::enabled()`).
    pub apps_on: bool,
    /// The unwalled process engine on (`deploy::process_engine_enabled()`).
    pub process_engine: bool,
    pub helper_kind: Option<Kind>,
    pub helper_protocol: u32,
    pub helper_version: Option<String>,
    /// The helper's `apps status` JSON (protocol ≥ 6).
    pub helper_status: Option<J>,
    pub helper_status_error: Option<String>,
    pub kernel: Option<String>,
    /// `/sys/fs/cgroup/cgroup.controllers` (None = no cgroup v2).
    pub cgroup2: Option<String>,
    pub systemd: Option<String>,
    pub ptrace_scope: Option<String>,
    pub userns_restricted: Option<String>,
    /// Live controllers in `user@<k2app uid>.service` (None = not running).
    pub delegated: Option<String>,
    /// Versions the daemon itself can see (`--version`, no root).
    pub podman: Option<String>,
    pub crun: Option<String>,
    pub youki: Option<String>,
    pub pasta: bool,
    pub conmon: Option<String>,
    /// AR43: an owner confirm works headless (vault password or an Owner
    /// Connect login). `None` off Linux (Touch ID / login password).
    pub headless_confirm: Option<bool>,
    /// The engine's `version` answer, or why it didn't answer (S11).
    pub engine: Option<Result<J, String>>,
    pub skopeo: bool,
    /// `/etc/os-release` (lane P: is K2's Podman bundle for this box?).
    pub os_release: Option<String>,
    /// K2's Podman bundle is installed (`/opt/k2/podman`, lane P).
    pub podman_bundle: bool,
    /// S17: `k2_core::agents_leaf::status_json()` (None off Linux).
    pub agents_leaf: Option<J>,
    /// 0.46.3 F5: bytes free on `/` and `/var` (empty off Linux).
    pub disk_free: Vec<(String, u64)>,
}

fn s(v: &Option<String>) -> &str {
    v.as_deref().unwrap_or("")
}

fn major(v: &str) -> Option<u32> {
    v.split('.').next()?.parse().ok()
}

fn kernel_ok(v: &str) -> bool {
    let mut it = v.split(|c: char| !c.is_ascii_digit());
    let (a, b) = (
        it.next().and_then(|x| x.parse::<u32>().ok()),
        it.next().and_then(|x| x.parse::<u32>().ok()),
    );
    // 5.11: rootless overlay and the idmapping Podman 5 leans on.
    matches!((a, b), (Some(a), Some(b)) if a > 5 || (a == 5 && b >= 11))
}

struct Check {
    id: &'static str,
    status: &'static str,
    detail: String,
    fix: Option<String>,
}

fn c(
    id: &'static str,
    status: &'static str,
    detail: impl Into<String>,
    fix: Option<&str>,
) -> Check {
    Check {
        id,
        status,
        detail: detail.into(),
        fix: fix.map(str::to_string),
    }
}

const PREPARE: &str = concat!(cli_name!(), " app box prepare (owner)");
/// The engine rows' fix (Settings → Apps → This server → Install App engine).
const ENGINE_FIX: &str = concat!(cli_name!(), " app engine install (owner)");
/// Lane P: the fix on a box K2's Podman bundle is for.
const PREPARE_PODMAN: &str = concat!(cli_name!(), " app box prepare --install-podman (owner; --dry-run first to see every change)");

/// The MAC row (§4.2 item 4) from `apps status`'s `mac`. AppArmor on but
/// the `k2-app` profile not applied is a gate failure: Apps would start
/// without their MAC layer. No MAC at all is a warning (the floor is still
/// user namespaces, seccomp, no capabilities and a read-only root).
fn mac_check(m: &J) -> Check {
    match m["lsm"].as_str() {
        Some("selinux") => c("mac", "ok", "SELinux enforcing: Apps run as container_t (Podman's labels)", None),
        Some("apparmor") if m["applied"].as_bool() == Some(true) => {
            c("mac", "ok", "AppArmor: Apps run under the k2-app profile (enforce)", None)
        }
        // The kernel has AppArmor but the box has no apparmor_parser: box
        // prep installs the distro's apparmor package (apt, pacman).
        Some("apparmor") if m.get("parser").is_some_and(J::is_null) => c(
            "mac",
            "fail",
            "AppArmor is on in the kernel but apparmor_parser isn't installed: box prep installs the distro's apparmor package, then loads the k2-app profile",
            Some(PREPARE),
        ),
        Some("apparmor") => c(
            "mac",
            "fail",
            format!(
                "AppArmor is on but the k2-app profile isn't applied (loaded: {}, profile {}, engine marker {}, process drop-in {})",
                m["loaded"].as_str().unwrap_or("no"),
                m["profile"].as_str().unwrap_or("?"),
                m["marker"].as_str().unwrap_or("?"),
                m["processDropin"].as_str().unwrap_or("?"),
            ),
            Some(PREPARE),
        ),
        Some(_) => c(
            "mac",
            "warn",
            "no MAC layer on this box (AppArmor and SELinux are off): Apps keep user namespaces, seccomp, no capabilities and a read-only root",
            None,
        ),
        None => c("mac", "unknown", "the root helper didn't report the MAC layer (update it)", None),
    }
}

/// The doctor: one row per readiness item, `ok` | `warn` | `fail` |
/// `unknown`. `ready` = no `fail` and no `unknown` among the gate rows.
pub fn doctor(f: &Facts) -> J {
    let h = f.helper_status.as_ref();
    let hs = |ptr: &str| h.and_then(|v| v.pointer(ptr)).cloned().unwrap_or(J::Null);
    let mut out: Vec<Check> = Vec::new();

    out.push(if f.linux {
        c("platform", "ok", "Linux", None)
    } else {
        c(
            "platform",
            "fail",
            "Apps run on Linux boxes only; this machine can build and validate Seeds (and, as a dev machine, run Apps with the unwalled process engine)",
            None,
        )
    });
    // Smoke r6: off Linux the box-prep rows (helper, kernel, Podman, k2app,
    // nft, …) have nothing to fix here; only what applies is shown.
    if !f.linux {
        out.push(process_engine_check(f));
        return finish(out, f, "crun".to_string(), None);
    }

    let helper_detail = match f.helper_kind {
        Some(Kind::Root) => format!(
            "k2-root-helper {} protocol {}",
            s(&f.helper_version),
            f.helper_protocol
        ),
        Some(Kind::NotAllowed) => "installed, but sudoers doesn't let the daemon run it".into(),
        _ => "not installed".into(),
    };
    out.push(match f.helper_kind {
        Some(Kind::Root) if f.helper_protocol >= APPS_MIN_PROTOCOL => {
            c("helper", "ok", helper_detail, None)
        }
        Some(Kind::Root) => c(
            "helper",
            "fail",
            format!("{helper_detail}; Apps need protocol {APPS_MIN_PROTOCOL}"),
            Some(concat!(cli_name!(), " root-helper update")),
        ),
        _ => c(
            "helper",
            "fail",
            helper_detail,
            Some(concat!(cli_name!(), " root-helper status (the install command)")),
        ),
    });
    if let Some(e) = &f.helper_status_error {
        out.push(c(
            "helperStatus",
            "fail",
            format!("apps status failed: {e}"),
            None,
        ));
    }

    out.push(match &f.kernel {
        Some(k) if kernel_ok(k) => c("kernel", "ok", k.clone(), None),
        Some(k) => c(
            "kernel",
            "fail",
            format!("{k}: Apps need Linux 5.11 or newer"),
            None,
        ),
        None => c("kernel", "unknown", "no /proc/sys/kernel/osrelease", None),
    });
    out.push(match &f.cgroup2 {
        Some(ctl) => c(
            "cgroupV2",
            "ok",
            format!("controllers: {}", ctl.trim()),
            None,
        ),
        None => c(
            "cgroupV2",
            "fail",
            "no unified cgroup v2 hierarchy at /sys/fs/cgroup",
            None,
        ),
    });
    out.push(match f.systemd.as_deref().and_then(major) {
        Some(v) if v >= 249 => c("systemd", "ok", format!("systemd {v}"), None),
        Some(v) => c(
            "systemd",
            "fail",
            format!("systemd {v}: Apps need 249 or newer"),
            None,
        ),
        None => c(
            "systemd",
            "unknown",
            "systemctl --version gave no version",
            None,
        ),
    });

    // Engine: the helper's view first (it ran as root), the daemon's second.
    let podman = hs("/engine/podman")
        .as_str()
        .map(str::to_string)
        .or_else(|| f.podman.clone());
    // Lane P: on Ubuntu 24.04 / Debian 12 box prep installs K2's bundle.
    let bundle_os = f.os_release.as_deref().and_then(k2_root_proto::podman::supported_os);
    let bundle = f.podman_bundle || hs("/engine/podmanSource").as_str() == Some("k2");
    out.push(match podman.as_deref() {
        Some(v) if major(v).is_some_and(|m| m >= PODMAN_MIN_MAJOR) && bundle => {
            c("podman", "ok", format!("{v} ({PRODUCT_NAME}'s bundle, {}; a distro Podman, if any, is left as it is)", k2_root_proto::podman::PREFIX), None)
        }
        Some(v) if major(v).is_some_and(|m| m >= PODMAN_MIN_MAJOR) => {
            c("podman", "ok", v.to_string(), None)
        }
        Some(v) if bundle_os.is_some() => c(
            "podman",
            "fail",
            format!(
                "Podman {v}: Apps need {PODMAN_MIN_MAJOR}+; box prep can install {PRODUCT_NAME}'s pinned Podman {} for the k2app user",
                k2_root_proto::podman::BUNDLE_VERSION
            ),
            Some(PREPARE_PODMAN),
        ),
        Some(v) => c(
            "podman",
            "fail",
            format!(
                "Podman {v}: Apps need {PODMAN_MIN_MAJOR}+ (Debian 13, Ubuntu 26.04, Fedora, Arch)"
            ),
            None,
        ),
        None if bundle_os.is_some() => c("podman", "fail", "Podman is not installed", Some(PREPARE_PODMAN)),
        None => c("podman", "fail", "Podman is not installed", Some(PREPARE)),
    });
    let pasta = hs("/engine/pasta").as_bool().unwrap_or(f.pasta);
    out.push(if pasta {
        c("pasta", "ok", k2_root_proto::podman::pick(bundle, k2_root_proto::podman::PASTA, k2_root_proto::apps::PASTA), None)
    } else {
        c(
            "pasta",
            "fail",
            "pasta (passt) is not installed",
            Some(PREPARE),
        )
    });
    let crun = hs("/engine/crun")
        .as_str()
        .map(str::to_string)
        .or_else(|| f.crun.clone());
    let youki = hs("/engine/youki")
        .as_str()
        .map(str::to_string)
        .or_else(|| f.youki.clone());
    let configured = hs("/engine/runtime").as_str().map(str::to_string);
    let active = configured.clone().unwrap_or_else(|| "crun".into());
    let active_present = match active.as_str() {
        "youki" => youki.is_some(),
        _ => crun.is_some(),
    };
    let rt_detail = format!(
        "active {active}{} · crun {} · youki {}",
        if configured.is_none() {
            " (default, not recorded)"
        } else {
            ""
        },
        crun.as_deref().unwrap_or("missing"),
        youki.as_deref().unwrap_or("not installed (opt-in)"),
    );
    out.push(match (active_present, configured.is_some()) {
        (true, true) => c("ociRuntime", "ok", rt_detail, None),
        (true, false) => c("ociRuntime", "warn", rt_detail, Some(PREPARE)),
        (false, _) => c("ociRuntime", "fail", rt_detail, Some(PREPARE)),
    });
    let conmon = hs("/engine/conmon")
        .as_str()
        .map(str::to_string)
        .or_else(|| f.conmon.clone());
    out.push(match conmon {
        Some(v) => c("conmon", "ok", v, None),
        None => c("conmon", "fail", "conmon is not installed", Some(PREPARE)),
    });

    // Box prep state (needs the helper's apps status).
    if h.is_none() {
        out.push(c(
            "boxPrep",
            "unknown",
            "needs k2-root-helper protocol 6 to read",
            None,
        ));
    } else {
        out.push(
            match (hs("/user/exists").as_bool(), hs("/user/ok").as_bool()) {
                (Some(true), Some(true)) => c(
                    "appUser",
                    "ok",
                    format!("k2app uid {}", hs("/user/uid")),
                    None,
                ),
                (Some(true), _) => c(
                    "appUser",
                    "fail",
                    format!(
                        "k2app exists but {}",
                        hs("/user/problem")
                            .as_str()
                            .unwrap_or("has the wrong shape")
                    ),
                    None,
                ),
                _ => c("appUser", "fail", "no k2app user", Some(PREPARE)),
            },
        );
        out.push(match hs("/subid/ok").as_bool() {
            Some(true) => c(
                "subid",
                "ok",
                format!("{} subordinate ids", hs("/subid/count")),
                None,
            ),
            _ => c(
                "subid",
                "fail",
                hs("/subid/problem")
                    .as_str()
                    .unwrap_or("no subordinate uid/gid range for k2app")
                    .to_string(),
                Some(PREPARE),
            ),
        });
        out.push(if hs("/linger").as_bool() == Some(true) {
            c("linger", "ok", "k2app's user manager runs at boot", None)
        } else {
            c("linger", "fail", "linger is off for k2app", Some(PREPARE))
        });
        let want = ["cpu", "io", "memory", "pids"];
        out.push(match (hs("/delegate").as_str(), f.delegated.as_deref()) {
            (Some("ok"), Some(live))
                if want
                    .iter()
                    .all(|w| live.split_whitespace().any(|x| x == *w)) =>
            {
                c(
                    "delegation",
                    "ok",
                    format!("user@k2app: {}", live.trim()),
                    None,
                )
            }
            (Some("ok"), Some(live)) => c(
                "delegation",
                "warn",
                format!(
                    "drop-in present, user@k2app still has only: {} (restart it)",
                    live.trim()
                ),
                None,
            ),
            (Some("ok"), None) => c(
                "delegation",
                "ok",
                "drop-in present (user@k2app not running yet)",
                None,
            ),
            (Some(st), _) => c(
                "delegation",
                "fail",
                format!("delegate drop-in {st}"),
                Some(PREPARE),
            ),
            _ => c(
                "delegation",
                "fail",
                "delegate drop-in unknown",
                Some(PREPARE),
            ),
        });
        out.push(match (hs("/ioCost/available").as_bool(), hs("/ioCost/enabled").as_bool()) {
            (Some(true), Some(true)) => c("ioCost", "ok", format!("enabled on {}", devs(&hs("/ioCost/devices"))), None),
            (Some(true), _) => c("ioCost", "fail", format!("off on {}", devs(&hs("/ioCost/devices"))), Some(PREPARE)),
            _ => c(
                "ioCost",
                "warn",
                "io.cost unavailable (not the host's cgroup root, or no blk-iocost): disk I/O between Apps and the cores is not isolated (stage W9)",
                None,
            ),
        });
        out.push(if hs("/reservedPorts/covered").as_bool() == Some(true) {
            c(
                "reservedPorts",
                "ok",
                format!(
                    "{} reserved",
                    hs("/reservedPorts/range").as_str().unwrap_or("")
                ),
                None,
            )
        } else {
            c(
                "reservedPorts",
                "fail",
                "the App gateway range is not in ip_local_reserved_ports",
                Some(PREPARE),
            )
        });
        out.push(if hs("/nft/current").as_bool() == Some(true) {
            c(
                "nft",
                "ok",
                "inet k2app: App sockets reach only the gateway, proxy and db ports",
                None,
            )
        } else {
            c(
                "nft",
                "fail",
                "the inet k2app table is missing (it is re-applied at boot)",
                Some(PREPARE),
            )
        });
        out.push(match hs("/processUnit").as_str() {
            Some("ok") => c(
                "processUnit",
                "ok",
                "k2app-process@.service (system unit, User=k2app)",
                None,
            ),
            Some(st) => c(
                "processUnit",
                "fail",
                format!("k2app-process@.service {st}"),
                Some(PREPARE),
            ),
            None => c("processUnit", "unknown", "", None),
        });
        out.push(mac_check(&hs("/mac")));
        out.push(if hs("/coresSlice/present").as_bool() == Some(true) {
            c(
                "coresSlice",
                "ok",
                format!(
                    "k2cores.slice MemoryMin={}",
                    hs("/coresSlice/memoryMin").as_str().unwrap_or("?")
                ),
                None,
            )
        } else {
            c(
                "coresSlice",
                "warn",
                "no k2cores.slice yet (the resource layer sets the floor)",
                None,
            )
        });
        // S17 / AR18: the agents' own memory budget inside the daemon's unit.
        out.push(agents_leaf_check(f.agents_leaf.as_ref()));
        if let Some(ch) = daemon_slice_check(f.agents_leaf.as_ref()) {
            out.push(ch);
        }
        if let Some(ch) = agent_identity_check(f.agents_leaf.as_ref()) {
            out.push(ch);
        }
        out.push(match (hs("/enginePresent").as_bool() == Some(true), &f.engine) {
            (true, Some(Ok(v)))
                if v["version"].as_str() == Some(env!("CARGO_PKG_VERSION"))
                    && v["protocol"].as_u64() == Some(k2_root_proto::engine::ENGINE_PROTOCOL as u64) =>
            {
                c(
                    "engine",
                    "ok",
                    &format!(
                        "k2-app-engine {} answering (protocol {}, runtime {})",
                        env!("CARGO_PKG_VERSION"),
                        k2_root_proto::engine::ENGINE_PROTOCOL,
                        v["runtime"].as_str().unwrap_or("?")
                    ),
                    None,
                )
            }
            (true, Some(Ok(v))) if v["version"].as_str() == Some(env!("CARGO_PKG_VERSION")) => c(
                "engine",
                "warn",
                &format!(
                    "k2-app-engine speaks protocol {} and this daemon {} ({CLI_NAME} app engine install)",
                    v["protocol"],
                    k2_root_proto::engine::ENGINE_PROTOCOL
                ),
                None,
            ),
            (true, Some(Ok(v))) => c(
                "engine",
                "warn",
                &format!("k2-app-engine {} answers; this daemon is {} ({CLI_NAME} app engine install)", v["version"].as_str().unwrap_or("?"), env!("CARGO_PKG_VERSION")),
                None,
            ),
            (true, _) => c("engine", "warn", concat!("k2-app-engine installed but not answering (", cli_name!(), " app engine install)"), Some(ENGINE_FIX)),
            (false, _) => c(
                "engine",
                "warn",
                concat!("k2-app-engine not installed yet: guarded Apps can't run until it is (", cli_name!(), " app engine install)"),
                Some(ENGINE_FIX),
            ),
        });
        out.push(if f.skopeo {
            c("skopeo", "ok", "skopeo present (fetches the pinned base image)", None)
        } else {
            c("skopeo", "warn", concat!("skopeo missing: guarded deploys can't fetch the base image (", cli_name!(), " app box prepare)"), None)
        });
    }

    // 0.46.3 F5: box prep refuses below the floor (never a readiness gate:
    // a prepared box with a full disk is a disk problem, not a prep one).
    if !f.disk_free.is_empty() {
        let have = f.disk_free.iter().map(|(p, b)| format!("{} free on {p}", k2_root_proto::apps::gib(*b))).collect::<Vec<_>>().join(", ");
        out.push(match k2_root_proto::apps::low_disk(&f.disk_free) {
            Some(msg) => c("disk", "warn", msg.trim_start_matches("low_disk: ").to_string(), Some(concat!("free space on the box, then ", cli_name!(), " app box prepare (owner)"))),
            None => c(
                "disk",
                "ok",
                format!("{have} (box prep needs {})", k2_root_proto::apps::gib(k2_root_proto::apps::MIN_FREE_BYTES)),
                None,
            ),
        });
    }

    out.push(match f.ptrace_scope.as_deref().map(str::trim) {
        Some("0") => c(
            "ptraceScope",
            "warn",
            "kernel.yama.ptrace_scope=0: agents (daemon uid) may ptrace the daemon (AR25)",
            None,
        ),
        Some(v) => c(
            "ptraceScope",
            "ok",
            format!("kernel.yama.ptrace_scope={v}"),
            None,
        ),
        None => c("ptraceScope", "ok", "no Yama", None),
    });
    if let Some("1") = f.userns_restricted.as_deref().map(str::trim) {
        out.push(c(
            "usernsRestricted",
            "warn",
            "Ubuntu restricts unprivileged user namespaces: process Apps run as system units for this reason (AR45)",
            None,
        ));
    }
    out.push(process_engine_check(f));
    if let Some(ok) = f.headless_confirm {
        out.push(if ok {
            c(OWNER_CONFIRM, "ok", OWNER_CONFIRM_OK, None)
        } else {
            c(OWNER_CONFIRM, "warn", OWNER_CONFIRM_WARN, Some(concat!(cli_name!(), " users add <your-name> --role owner --keep-password")))
        });
    }

    finish(out, f, active, configured)
}

/// The readiness row for the confirm (0.47.0, Rosson 12-05).
const OWNER_CONFIRM: &str = "ownerConfirm";
const OWNER_CONFIRM_OK: &str = "an Owner login's own password confirms the few steps that still ask (such as making an App key)";
const OWNER_CONFIRM_WARN: &str = "no Owner login: the few steps that still ask for a confirm (such as making an App key) wait until one exists; \
the vault password doesn't count (AR43)";

/// What applies a moved daemon slice: a reboot. Killing every process the
/// unit left behind works too, but it ends every agent session.
pub const SLICE_FIX: &str = "reboot the box tonight (or at a quiet time); killing every process the daemon's unit left \
     (systemctl kill --kill-whom=all, which ends every agent session) before a start also applies it";

const GUARD_FIX: &str = concat!(cli_name!(), " app box prepare --cores-mem-min <MiB> (owner): it adds the restart guard (k2-delegate-subgroup.conf)");

/// S17 / AR18 + 0.46.16: the agents' leaf (`k2_core::agents_leaf::
/// doctor_json`). Never part of readiness. Not ok when a restart of the
/// daemon would fail (controllers on in the unit cgroup, no restart guard:
/// 219/CGROUP), or when agent sessions run outside `agents/`.
fn agents_leaf_check(v: Option<&J>) -> Check {
    let Some(v) = v else { return c("agentsLeaf", "unknown", "", None) };
    let live = &v["live"];
    let n = |k: &str| live[k].as_u64().unwrap_or(0);
    if live["armed"] == true {
        return c(
            "agentsLeaf",
            "fail",
            format!(
                "the daemon's unit cgroup hands controllers down ({}) with no restart guard: its next start fails with status=219/CGROUP \
                 ({} process(es) outlive a stop under KillMode=process)",
                live["controllersOn"].as_array().map(|a| a.iter().filter_map(J::as_str).collect::<Vec<_>>().join(" ")).unwrap_or_default(),
                n("daemonProcs") + n("agentProcs")
            ),
            Some(GUARD_FIX),
        );
    }
    // Agent Isolation B4: with the owner's scopes on, the unit is not
    // delegated and there is no leaf by design.
    if v["scopeMode"] == true {
        return c("agentsLeaf", "ok", format!("no agents' leaf: {}", v["why"].as_str().unwrap_or("scope mode")), None);
    }
    if v["on"] != true {
        return c(
            "agentsLeaf",
            "warn",
            format!("agent sessions share the daemon's memory: {}", v["why"].as_str().unwrap_or("?")),
            Some(concat!(cli_name!(), " app box prepare --cores-mem-min <MiB> (owner), then restart the daemon")),
        );
    }
    let leaf = v["leaf"].as_str().unwrap_or("?");
    if live.is_object() && n("misplaced") > 0 {
        let none = n("sessions") > 0 && n("sessionsInLeaf") == 0;
        return c(
            "agentsLeaf",
            "warn",
            format!(
                "{}: {} agent process(es) still in daemon/ ({} of {} sessions in {leaf}), outside the agents' memory budget",
                if none { "agents/ holds none of the agent sessions" } else { "some agent processes run outside agents/" },
                n("misplaced"),
                n("sessionsInLeaf"),
                n("sessions"),
            ),
            Some(concat!("restart the daemon; if it stays, send the daemon log ([agents] lines) with ", cli_name!(), " send-feedback")),
        );
    }
    let sessions = if live.is_object() { format!(", {} of {} sessions", n("sessionsInLeaf"), n("sessions")) } else { String::new() };
    c(
        "agentsLeaf",
        "ok",
        format!("agent sessions in {leaf} (memory.high {}{sessions}; restart guard {})", v["memoryHigh"].as_str().unwrap_or("?"), v["guard"].as_str().unwrap_or("?")),
        None,
    )
}

/// Agent Isolation M1: per-agent cgroup identity (`doctor_json().identity`,
/// `k2_core::agent_cgroup::status_json`). Never part of readiness. `warn`
/// while the emergency off-switch is set; `info`-level `ok` when the box
/// can't have it (says why, and that passports are accepted as before).
fn agent_identity_check(v: Option<&J>) -> Option<Check> {
    let id = v?.get("identity")?;
    let s = id["identity"].as_str().unwrap_or("?");
    let landlock = match id["landlock"]["abi"].as_i64() {
        Some(n) => format!("Landlock ABI {n} (the per-agent folder fence can be turned on)"),
        None => format!("no Landlock ({}): the folder fence can't be turned on", id["landlock"]["why"].as_str().unwrap_or("?")),
    };
    Some(match s {
        "on" => {
            let n = id["agents"].as_array().map(|a| a.len()).unwrap_or(0);
            c(
                "agentIdentity",
                "ok",
                format!(
                    "agent cgroup identity on under {} ({n} agent cgroup(s)), placed by the root helper: {}. {landlock}",
                    id["agentsCgroup"].as_str().unwrap_or("?"),
                    id["claim"].as_str().unwrap_or("?")
                ),
                None,
            )
        }
        "off" => c(
            "agentIdentity",
            "warn",
            format!("agent cgroup identity is OFF by the emergency switch ({}): passports are accepted from any process. {landlock}", id["switch"].as_str().unwrap_or("?")),
            Some("remove K2_AGENT_CGROUP_IDENTITY=0 from the daemon's environment once the box is fixed, then restart the daemon"),
        ),
        _ if id["traceable"].as_bool() == Some(true) => c(
            "agentIdentity",
            "ok",
            format!(
                "agent cgroup identity unavailable ({}); sessions are placed by the daemon in cgroups the server user owns under {}: {}. {landlock}",
                id["why"].as_str().unwrap_or("?"),
                id["agentsCgroup"].as_str().unwrap_or("?"),
                id["claim"].as_str().unwrap_or("?")
            ),
            None,
        ),
        _ => c(
            "agentIdentity",
            "ok",
            format!("agent cgroup identity unavailable here ({}): passports are accepted as before. {landlock}", id["why"].as_str().unwrap_or("?")),
            None,
        ),
    })
}

/// 0.46.16: `Slice=` moves the daemon only at a reboot. A restart keeps the
/// old slice, so the cores' `MemoryMin` floor doesn't cover the daemon yet;
/// a stop then start while its processes live (KillMode=process: ptyd,
/// agent sessions, frpc, published services) fails to start it at all
/// (verified on systemd 255), so K2 never suggests one. Only when the
/// unit's slice and the running one are both known.
fn daemon_slice_check(v: Option<&J>) -> Option<Check> {
    let v = v?;
    let (want, run) = (v["unitSlice"].as_str()?, v["runningSlice"].as_str()?);
    Some(if want == run {
        c("daemonSlice", "ok", format!("the daemon runs in {run}"), None)
    } else {
        c(
            "daemonSlice",
            "warn",
            format!(
                "the daemon runs in {run}, its unit says {want}: the cores' memory floor covers it only after a reboot \
                 (a restart keeps the old slice; don't stop and start the daemon for it: with its agents and other processes alive the start fails)"
            ),
            Some(SLICE_FIX),
        )
    })
}

/// 0.46.3: the unwalled process engine is its own owner opt-in (never
/// part of readiness; a warning while it is on).
fn process_engine_check(f: &Facts) -> Check {
    if f.process_engine {
        c(
            "processEngine",
            "warn",
            "the unwalled process engine is on (K2_APPS_PROCESS=1 or appsProcessEngine): Apps without a wall run as the daemon's user. Dev machines only",
            Some("turn appsProcessEngine off (owner) and unset K2_APPS_PROCESS"),
        )
    } else if !f.linux {
        c("processEngine", "ok", "the unwalled process engine is off: no App runs on this machine", None)
    } else {
        c("processEngine", "ok", "the unwalled process engine is off: Apps run in their guarded container (or as the owner's process exception)", None)
    }
}

fn finish(out: Vec<Check>, f: &Facts, active: String, configured: Option<String>) -> J {
    const GATE: &[&str] = &[
        "platform",
        "helper",
        "helperStatus",
        "kernel",
        "cgroupV2",
        "systemd",
        "podman",
        "pasta",
        "ociRuntime",
        "conmon",
        "boxPrep",
        "appUser",
        "subid",
        "linger",
        "delegation",
        "reservedPorts",
        "nft",
        "processUnit",
        "mac",
    ];
    // 0.46.16: the gate rows that make it NOT READY, named (the stock
    // provisioner's stop and the owner's card say which).
    let blocking: Vec<&str> = out
        .iter()
        .filter(|ch| GATE.contains(&ch.id) && ch.status != "ok" && ch.status != "warn")
        .map(|ch| ch.id)
        .collect();
    let ready = blocking.is_empty();
    let checks: Vec<J> = out
        .into_iter()
        .map(|ch| json!({"id": ch.id, "status": ch.status, "detail": ch.detail, "fix": ch.fix}))
        .collect();
    json!({
        "ready": ready,
        "blocking": blocking,
        "apps": f.apps_on,
        "processEngine": f.process_engine,
        "linux": f.linux,
        "helperProtocol": f.helper_protocol,
        "appsMinProtocol": APPS_MIN_PROTOCOL,
        "runtime": active,
        "runtimeRecorded": configured.is_some(),
        "checks": checks,
        "helperStatus": f.helper_status,
    })
}

fn devs(v: &J) -> String {
    let d: Vec<String> = v
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x["dev"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    if d.is_empty() {
        "no disk found".into()
    } else {
        d.join(", ")
    }
}

// ── gathering (Linux, no root) ──────────────────────────────────────────

fn read_trim(p: &str) -> Option<String> {
    std::fs::read_to_string(p)
        .ok()
        .map(|s| s.trim().to_string())
}

fn version_of(abs: &str) -> Option<String> {
    if !std::path::Path::new(abs).exists() {
        return None;
    }
    let out = k2_core::bg_proc::command(abs)
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    text.split(|c: char| c.is_whitespace() || c == ',')
        .map(|w| w.trim_start_matches('v'))
        .find(|w| {
            let p: Vec<&str> = w.split('.').collect();
            p.len() >= 2
                && p.iter()
                    .all(|x| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit()))
        })
        .map(str::to_string)
}

fn app_uid() -> Option<u32> {
    let pw = std::fs::read_to_string("/etc/passwd").ok()?;
    pw.lines().find_map(|l| {
        let f: Vec<&str> = l.split(':').collect();
        (f.len() == 7 && f[0] == k2_root_proto::apps::APP_USER)
            .then(|| f[2].parse().ok())
            .flatten()
    })
}

fn headless_confirm() -> Option<bool> {
    let owner_login = k2_core::connect_users::list_users()
        .map(|u| u.iter().any(|u| !u.disabled && u.role == Role::Owner))
        .unwrap_or(false);
    let vault_password = crate::vault::get().map(|v| v.has_confirm_password()).unwrap_or(false);
    headless_confirm_from(cfg!(target_os = "macos") || cfg!(windows), owner_login, vault_password)
}

/// Can a person confirm the steps that still ask, on this box (0.47.0,
/// Rosson 12-05)? The person's own password: an Owner login's, or Touch ID
/// or Windows Hello where the computer has one (`os_check`: no row then).
/// A vault password doesn't count: it is never a confirm method.
fn headless_confirm_from(os_check: bool, owner_login: bool, vault_password: bool) -> Option<bool> {
    let _ = vault_password;
    if os_check {
        return None;
    }
    Some(owner_login)
}

/// Read the box. Off Linux only the platform/preview rows are real.
pub fn gather() -> Facts {
    let st = root_helper::state();
    let mut f = Facts {
        linux: cfg!(target_os = "linux"),
        apps_on: k2_core::deploy::enabled(),
        process_engine: k2_core::deploy::process_engine_enabled(),
        helper_kind: Some(st.kind),
        helper_protocol: st.protocol,
        helper_version: st.version.clone(),
        ..Facts::default()
    };
    if !f.linux {
        return f;
    }
    apply_helper_status(&mut f, &st, |argv| root_helper::call_text(argv, None));
    f.agents_leaf = Some(k2_core::agents_leaf::doctor_json());
    f.kernel = read_trim("/proc/sys/kernel/osrelease");
    f.cgroup2 = read_trim("/sys/fs/cgroup/cgroup.controllers");
    f.systemd = k2_core::bg_proc::command("/usr/bin/systemctl")
        .arg("--version")
        .output()
        .ok()
        .and_then(|o| {
            let t = String::from_utf8_lossy(&o.stdout).to_string();
            t.split_whitespace().nth(1).map(str::to_string)
        });
    f.ptrace_scope = read_trim("/proc/sys/kernel/yama/ptrace_scope");
    f.userns_restricted = read_trim("/proc/sys/kernel/apparmor_restrict_unprivileged_userns");
    if let Some(uid) = app_uid() {
        f.delegated = read_trim(&format!(
            "/sys/fs/cgroup/user.slice/user-{uid}.slice/user@{uid}.service/cgroup.controllers"
        ));
    }
    // What k2app runs: K2's Podman bundle when installed (lane P).
    f.os_release = std::fs::read_to_string(k2_root_proto::podman::OS_RELEASE).ok();
    f.podman_bundle = k2_root_proto::podman::installed();
    f.podman = version_of(k2_root_proto::podman::podman_bin());
    f.crun = version_of(k2_root_proto::podman::crun_bin());
    f.youki = version_of(k2_root_proto::apps::YOUKI);
    f.pasta = std::path::Path::new(k2_root_proto::podman::pasta_bin()).exists();
    f.conmon = if f.podman_bundle {
        version_of(k2_root_proto::podman::CONMON)
    } else {
        k2_root_proto::apps::CONMON.iter().find_map(|p| version_of(p))
    };
    f.headless_confirm = headless_confirm();
    f.disk_free = disk_free_now();
    f.skopeo = std::path::Path::new(super::guarded::SKOPEO).exists();
    if std::path::Path::new(k2_root_proto::engine::SOCKET).exists() {
        f.engine = Some(super::guarded::engine_version());
    }
    f
}

/// Bytes free on [`k2_root_proto::apps::FREE_CHECK_PATHS`] (a path statvfs
/// can't read is left out).
pub fn disk_free_now() -> Vec<(String, u64)> {
    k2_root_proto::apps::FREE_CHECK_PATHS
        .iter()
        .filter_map(|p| Some((p.to_string(), k2_core::fs_commands::free_disk_space(std::path::Path::new(p))?)))
        .collect()
}

fn apply_helper_status(
    f: &mut Facts,
    st: &RootHelperState,
    call: impl Fn(&[String]) -> Result<String, String>,
) {
    if !st.usable(APPS_MIN_PROTOCOL) {
        return;
    }
    match call(&["apps".to_string(), "status".to_string()]) {
        Ok(text) => match serde_json::from_str::<J>(&text) {
            Ok(v) => f.helper_status = Some(v),
            Err(_) => f.helper_status_error = Some("not JSON".into()),
        },
        Err(e) => f.helper_status_error = Some(e),
    }
}

// ── prepare ─────────────────────────────────────────────────────────────

/// prd-named-pg-clusters-v1 §9a: with a root helper on protocol 15
/// (`pgnamed`), the `k2app` table admits each App to its own database
/// ports only (`per-app`, `k2app_v6`); below it, the whole band as before.
pub fn per_app_db() -> bool {
    crate::sql::sysops::pgnamed_ok(&root_helper::state())
}

/// The database token of `apps nft apply`.
pub fn nft_db_token() -> String {
    if per_app_db() {
        k2_root_proto::verbs::NFT_DB_PER_APP.to_string()
    } else {
        DB_PORTS.token()
    }
}

/// What the owner asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrepareOpts {
    pub runtime: OciRuntime,
    /// `apps cores-slice <MiB>` (the resource layer sets real defaults).
    pub cores_mem_min_mib: Option<u64>,
    /// `apps budget <MiB> <tasks>`.
    pub budget: Option<(u64, u64)>,
}

/// The verbs, in order. Delegation before linger, so the user manager
/// starts with every controller (stage W2: restarting user@ after the
/// fact failed once).
pub fn plan(o: &PrepareOpts) -> Vec<Vec<String>> {
    let sv = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let mut p = vec![sv(&["apps", "packages", "install"])];
    if o.runtime == OciRuntime::Youki {
        p.push(sv(&["apps", "packages", "install-youki"]));
    }
    p.extend([
        sv(&["apps", "ensure-user"]),
        sv(&["apps", "subid"]),
        sv(&["apps", "delegate", "on"]),
        sv(&["apps", "linger", "on"]),
        sv(&["apps", "reserve-ports", "on"]),
        sv(&["apps", "io-cost", "on"]),
        sv(&[
            "apps",
            "nft",
            "apply",
            &GATEWAY_PORTS.token(),
            &PROXY_PORTS.token(),
            &nft_db_token(),
        ]),
        sv(&["apps", "process-unit", "on"]),
        // After the process template: its AppArmor drop-in sits next to it.
        sv(&["apps", "apparmor", "on"]),
        sv(&["apps", "runtime", o.runtime.as_str()]),
    ]);
    if let Some(n) = o.cores_mem_min_mib {
        p.push(sv(&["apps", "cores-slice", &n.to_string()]));
    }
    if let Some((m, t)) = o.budget {
        p.push(sv(&["apps", "budget", &m.to_string(), &t.to_string()]));
    }
    p
}

/// Run the plan through `call` (the root helper), stopping at the first
/// failure. `Err` carries the steps so far.
pub fn prepare_with(
    o: &PrepareOpts,
    call: impl Fn(&[String]) -> Result<String, String>,
) -> Result<J, J> {
    prepare_steps(plan(o), call)
}

/// Run a given plan (lane P: [`plan`] with the Podman install in it).
pub fn prepare_steps(
    plan: Vec<Vec<String>>,
    call: impl Fn(&[String]) -> Result<String, String>,
) -> Result<J, J> {
    let mut steps = Vec::new();
    for argv in plan {
        let verb = argv.join(" ");
        match call(&argv) {
            Ok(text) => {
                let result = serde_json::from_str::<J>(&text).unwrap_or(J::String(text));
                steps.push(json!({"verb": verb, "ok": true, "result": result}));
            }
            Err(e) => {
                steps.push(json!({"verb": verb, "ok": false, "error": e}));
                return Err(json!({"steps": steps, "failedStep": verb}));
            }
        }
    }
    Ok(json!({"steps": steps}))
}

/// Box prep is the owner's (§8.5: passports refused, Admin logins too).
pub(crate) fn may_prepare(who: &Who) -> R<()> {
    need_credential(who)?;
    match who {
        Who::Owner
        | Who::Login {
            role: Role::Owner, ..
        } => Ok(()),
        Who::Agent { .. } | Who::Shell { .. } => Err(no(
            "owner_only",
            403,
            concat!("box prep is the owner's: ask your owner to run it (Settings → Cores → Apps → This server → Prepare this server, or \
             ", cli_name!(), " app box prepare from a terminal outside ", product_name!(), "); you may run ", cli_name!(), " app box prepare --dry-run to see what it would change"),
        )),
        _ => Err(no("owner_only", 403, "box prep is the owner's")),
    }
}

pub(crate) fn parse_opts(body: &J) -> R<PrepareOpts> {
    let runtime = match body.get("runtime").and_then(J::as_str) {
        None => OciRuntime::Crun,
        Some(r) => OciRuntime::parse(r).ok_or_else(|| {
            no(
                "bad_request",
                400,
                "runtime is crun (the default) or youki (opt-in)",
            )
        })?,
    };
    let num = |k: &str| body.get(k).and_then(J::as_u64);
    let cores_mem_min_mib = num("coresMemMinMib");
    let budget = match (num("appsMemMaxMib"), num("appsTasksMax")) {
        (Some(m), Some(t)) => Some((m, t)),
        (None, None) => None,
        _ => {
            return Err(no(
                "bad_request",
                400,
                "appsMemMaxMib and appsTasksMax go together",
            ))
        }
    };
    Ok(PrepareOpts {
        runtime,
        cores_mem_min_mib,
        budget,
    })
}

// ── routes ──────────────────────────────────────────────────────────────

/// `GET /cli/app/box`.
pub(crate) fn box_route(who: &Who) -> R<J> {
    need_credential(who)?;
    let mut out = doctor(&gather());
    // 0.46.3: legacy --cmd services (unwalled until moved to an App; no
    // cut-over is set). Reported, never part of `ready`.
    out["legacyServices"] = json!(super::legacy::services(who));
    out["autoPrepare"] = super::auto_prepare::status_json();
    // Kept for compatibility: null, no cut-over is set.
    out["cutover"] = json!(k2_core::app_grace::CUTOVER_RELEASE);
    // 0.46.4 (update continuity R9): the engine heal's view, for Settings.
    if let Some(e) = super::engine_heal::app_engine_json() {
        out["appEngine"] = e;
    }
    Ok(out)
}

/// The Podman version the doctor goes by: the helper's view first (it
/// ran as root), the daemon's second.
fn podman_seen(f: &Facts) -> Option<String> {
    f.helper_status
        .as_ref()
        .and_then(|v| v.pointer("/engine/podman"))
        .and_then(J::as_str)
        .map(str::to_string)
        .or_else(|| f.podman.clone())
}

/// `POST /cli/app/box/prepare {runtime?, coresMemMinMib?, appsMemMaxMib?,
/// appsTasksMax?, installPodman?, dryRun?, podmanFrom?}`. Lane P: on a box
/// K2's Podman bundle is for, Podman < 5 stops prepare with
/// `podman_install_needed` unless `installPodman` (then the bundle goes in
/// before `packages install`); `dryRun` reports and changes nothing.
pub(crate) fn prepare_route(who: &Who, body: &J) -> R<J> {
    use super::podman_install as pi;
    let pod = pi::parse(body)?;
    if pod.dry_run {
        pi::may_dry_run(who)?;
    } else {
        may_prepare(who)?;
    }
    let opts = parse_opts(body)?;
    if pod.dry_run {
        let f = gather();
        let d = pi::decide(podman_seen(&f).as_deref(), f.podman_bundle, f.os_release.as_deref());
        let p = match d {
            pi::Decision::Offer { .. } => pi::plan_with_install(plan(&opts)),
            _ => plan(&opts),
        };
        // The packages `apps packages install` would add (only the missing
        // ones): K2's Podman runs k2app when it is there or this prep
        // installs it (an Offer's plan carries the install).
        let bundle = f.podman_bundle || matches!(d, pi::Decision::Offer { .. });
        let mac = f.helper_status.as_ref().and_then(|h| h.get("mac"));
        let apparmor = mac.is_some_and(|m| m["lsm"].as_str() == Some("apparmor") && m.get("parser").is_some_and(J::is_null));
        let exists = |p: &str| std::path::Path::new(p).exists();
        let probe = pi::PackageProbe { exists: &exists, installed: &pi::package_installed };
        let packages = pi::packages_json(bundle, apparmor, &probe);
        return Ok(pi::dry_run(&d, &pod, &p, app_uid(), doctor(&f), packages));
    }
    if !cfg!(target_os = "linux") {
        return Err(no("linux_only", 409, "Apps run on Linux boxes only"));
    }
    // F9: one root sequence at a time (hosted mail, the helper heal, the
    // automatic prep, the engine install).
    let _held = root_helper::busy::try_hold("an App box prep").map_err(|e| no("root_busy", 409, e))?;
    prepare_core(&opts, &pod, &super::routes::actor(who))
}

/// The prepare itself (the owner's route, and the automatic prep the
/// owner's `appsAutoPrepare` allows, `auto_prepare`): K2's Podman when
/// `pod.install` and the box needs it, then the plan, through the root
/// helper. `by` is the audit actor.
pub(crate) fn prepare_core(opts: &PrepareOpts, pod: &super::podman_install::PodmanOpts, by: &str) -> R<J> {
    use super::podman_install as pi;
    if !cfg!(target_os = "linux") {
        return Err(no("linux_only", 409, "Apps run on Linux boxes only"));
    }
    let st = root_helper::state();
    if !st.usable(APPS_MIN_PROTOCOL) {
        return Err(no(
            "helper_needed",
            409,
            root_helper::helper_needed("App box prep", APPS_MIN_PROTOCOL, &st),
        ));
    }
    // F5: nothing starts on a nearly full disk (the helper checks again).
    if let Some(msg) = k2_root_proto::apps::low_disk(&disk_free_now()) {
        return Err(no("low_disk", 409, msg));
    }
    // Lane P: K2's Podman, opted in, before any step (never on upgrade).
    let before = gather();
    let d = pi::decide(podman_seen(&before).as_deref(), before.podman_bundle, before.os_release.as_deref());
    let tarball = pi::prepare_step(pod, &d, &st, app_uid())?;
    let steps = match &tarball {
        Some(_) => pi::plan_with_install(plan(&opts)),
        None => plan(&opts),
    };
    let res = prepare_steps(steps, |argv| match (&tarball, pi::is_install(argv)) {
        (Some(t), true) => root_helper::call_text(argv, Some(&t.bytes)),
        _ => root_helper::call_text(argv, None),
    });
    root_helper::invalidate();
    if tarball.is_some() {
        let r = match &res {
            Ok(_) => "ok".to_string(),
            Err(v) if v["failedStep"] == "apps podman install" => format!(
                "failed {}",
                v["steps"].as_array().and_then(|s| s.last()).map(|s| s["error"].to_string()).unwrap_or_default()
            ),
            Err(_) => "ok (a later box prep step failed)".to_string(),
        };
        let signed = tarball.as_ref().map(|t| format!(" from={} signedBy={} key={}", t.from, t.signer.role, t.signer.key_id)).unwrap_or_default();
        super::grace::audit("app-podman-install", by, &format!("{r} version={}{signed}", k2_root_proto::podman::BUNDLE_VERSION));
    }
    let doc = doctor(&gather());
    match res {
        Ok(mut v) => {
            v["ok"] = json!(true);
            v["runtime"] = json!(opts.runtime.as_str());
            v["podman"] = match (&tarball, &d) {
                (Some(t), _) => json!({
                    "action": "installed", "version": k2_root_proto::podman::BUNDLE_VERSION, "prefix": k2_root_proto::podman::PREFIX,
                    "from": t.from, "signedBy": t.signer.role, "keyId": t.signer.key_id,
                    "warning": t.signer.flagged.then_some(concat!("signed with ", product_name!(), "'s BACKUP release key (accepted): the primary key should sign the mirror")),
                }),
                (None, pi::Decision::Keep { version, source }) => json!({"action": "keep", "have": version, "source": source}),
                (None, _) => json!({"action": "distro"}),
            };
            if let Some(n) = prepare_notes(&opts, &doc) {
                v["notes"] = n;
            }
            if let Some(a) = apply_offer(&opts, &doc) {
                v["apply"] = json!(a);
            }
            v["box"] = doc;
            Ok(v)
        }
        Err(v) => {
            let failed = v["failedStep"].as_str().unwrap_or("").to_string();
            let mut r: Refusal = no(
                "box_prep_failed",
                409,
                format!("box prep stopped at `{failed}`"),
            );
            let mut extra = v;
            extra["box"] = doc;
            r.extra = Some(extra);
            Err(r)
        }
    }
}

/// 0.46.16: what the owner still has to do after a prepare with a cores
/// floor: restart the daemon (Delegate= and its restart guard apply at the
/// next start), and, while its slice still differs, a reboot for the
/// memory floor (`daemonSlice`). Never a stop and start.
/// How the owner applies a prepare with a cores floor (`apply` in its
/// answer; a later "Get this server ready" card reads it):
/// `reboot_tonight` while the daemon's slice moved (only a reboot applies
/// it; a stop then start with live agents fails to start the daemon), else
/// `restart` (the restart guard and Delegate= apply at the next start). Never
/// a stop and start.
pub fn apply_offer(opts: &PrepareOpts, doc: &J) -> Option<&'static str> {
    opts.cores_mem_min_mib?;
    let pending = doc["checks"].as_array().is_some_and(|a| a.iter().any(|c| c["id"] == "daemonSlice" && c["status"] != "ok"));
    Some(if pending { "reboot_tonight" } else { "restart" })
}

pub fn prepare_notes(opts: &PrepareOpts, doc: &J) -> Option<J> {
    opts.cores_mem_min_mib?;
    let mut notes = vec![json!("Restart the daemon so Delegate=yes and its restart guard (k2-delegate-subgroup.conf) apply")];
    let slice = doc["checks"].as_array().and_then(|a| a.iter().find(|c| c["id"] == "daemonSlice"));
    if let Some(ch) = slice.filter(|c| c["status"] != "ok") {
        notes.push(json!(format!("Reboot the box to apply the cores' memory floor to the daemon: {}", ch["detail"].as_str().unwrap_or(""))));
    }
    Some(J::Array(notes))
}

/// After every boot: the nft table and io.cost don't survive a reboot, and
/// another sysctl file can drop the reserved range. Re-apply the open
/// (tightening) verbs on a prepared box. Linux, Apps on, helper ≥ 6.
pub fn spawn_boot_reapply() {
    if !cfg!(target_os = "linux") || !k2_core::deploy::enabled() {
        return;
    }
    std::thread::Builder::new()
        .name("app-box-reapply".into())
        .spawn(|| {
            let st = root_helper::state();
            if !st.usable(APPS_MIN_PROTOCOL) {
                return;
            }
            let status = root_helper::call_text(&["apps".into(), "status".into()], None)
                .ok()
                .and_then(|t| serde_json::from_str::<J>(&t).ok());
            for argv in reapply_plan(status.as_ref()) {
                if let Err(e) = root_helper::call_text(&argv, None) {
                    k2_core::log_debug!("[apps] box re-apply `{}` failed: {e}", argv.join(" "));
                }
            }
        })
        .ok();
}

/// The verbs to re-apply, given `apps status` (nothing unless the box was
/// prepared: k2app exists and has the right shape).
pub fn reapply_plan(status: Option<&J>) -> Vec<Vec<String>> {
    let Some(s) = status else { return Vec::new() };
    if s.pointer("/user/ok").and_then(J::as_bool) != Some(true) {
        return Vec::new();
    }
    let sv = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let mut p = Vec::new();
    // 0.46.11: a protocol-15 helper's per-App table (`perApp`) replaces
    // the band table on the next boot (prd-named-pg-clusters-v1 §9a).
    let want_per_app = per_app_db();
    if s.pointer("/nft/current").and_then(J::as_bool) != Some(true)
        || (want_per_app && s.pointer("/nft/perApp").and_then(J::as_bool) != Some(true))
    {
        p.push(sv(&[
            "apps",
            "nft",
            "apply",
            &GATEWAY_PORTS.token(),
            &PROXY_PORTS.token(),
            &nft_db_token(),
        ]));
    }
    if s.pointer("/reservedPorts/file").and_then(J::as_bool) == Some(true)
        && s.pointer("/reservedPorts/covered").and_then(J::as_bool) != Some(true)
    {
        p.push(sv(&["apps", "reserve-ports", "on"]));
    }
    if s.pointer("/ioCost/available").and_then(J::as_bool) == Some(true)
        && s.pointer("/ioCost/enabled").and_then(J::as_bool) != Some(true)
    {
        p.push(sv(&["apps", "io-cost", "on"]));
    }
    // AppArmor box whose k2-app profile isn't loaded in enforce mode (or a
    // pointer to it went missing): load it again before any App starts.
    if s.pointer("/mac/lsm").and_then(J::as_str) == Some("apparmor")
        && s.pointer("/mac/applied").and_then(J::as_bool) != Some(true)
    {
        p.push(sv(&["apps", "apparmor", "on"]));
    }
    // 0.46.16: a box prepared before the daemon's restart guard (or whose
    // systemd moved past 254) gets it from the same floor: until then this
    // daemon keeps its unit whole (agents_leaf), so the next restart arms
    // the agents' leaf safely. Only a helper that reports the guard.
    if let Some(guards) = s.pointer("/coresSlice/daemonGuard").and_then(J::as_object) {
        let floor = s
            .pointer("/coresSlice/memoryMin")
            .and_then(J::as_str)
            .and_then(|m| m.trim_end_matches('M').parse::<u64>().ok());
        if let Some(n) = floor.filter(|_| guards.values().any(|g| g != "ok")) {
            p.push(sv(&["apps", "cores-slice", &n.to_string()]));
        }
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn good_status() -> J {
        json!({
            "user": {"exists": true, "ok": true, "uid": 996},
            "subid": {"ok": true, "count": 4194304},
            "linger": true,
            "delegate": "ok",
            "ioCost": {"available": true, "enabled": true, "devices": [{"dev": "259:0", "enabled": true}]},
            "reservedPorts": {"covered": true, "file": true, "range": "38600-38999"},
            "nft": {"table": true, "current": true},
            "processUnit": "ok",
            "mac": {"lsm": "apparmor", "applied": true, "loaded": "enforce", "profile": "ok", "marker": "ok", "processDropin": "ok"},
            "coresSlice": {"present": false},
            "engine": {"podman": "5.4.2", "podmanOk": true, "pasta": true, "crun": "1.21", "youki": null,
                       "conmon": "2.1.12", "runtime": "crun"},
            "enginePresent": false,
        })
    }

    fn good() -> Facts {
        Facts {
            linux: true,
            apps_on: true,
            helper_kind: Some(Kind::Root),
            helper_protocol: 6,
            helper_version: Some("0.46.0".into()),
            helper_status: Some(good_status()),
            kernel: Some("6.12.48+deb13-amd64".into()),
            cgroup2: Some("cpuset cpu io memory hugetlb pids rdma misc".into()),
            systemd: Some("257".into()),
            ptrace_scope: Some("1".into()),
            delegated: Some("cpuset cpu io memory pids".into()),
            headless_confirm: Some(true),
            ..Facts::default()
        }
    }

    fn status_of<'a>(d: &'a J, id: &str) -> &'a str {
        d["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == id)
            .unwrap_or_else(|| panic!("no check {id}"))["status"]
            .as_str()
            .unwrap()
    }

    /// 0.46.1: the engine check is ok only for this daemon's version AND
    /// engine protocol (3); an engine on protocol 2 is told to reinstall.
    #[test]
    fn the_engine_check_names_its_protocol() {
        let mut f = good();
        f.helper_status.as_mut().unwrap()["enginePresent"] = json!(true);
        f.engine = Some(Ok(json!({"version": env!("CARGO_PKG_VERSION"), "protocol": 3, "runtime": "crun"})));
        let d = doctor(&f);
        assert_eq!(status_of(&d, "engine"), "ok", "{d}");
        let detail = d["checks"].as_array().unwrap().iter().find(|c| c["id"] == "engine").unwrap()["detail"].clone();
        assert!(detail.as_str().unwrap().contains("protocol 3"), "{detail}");
        f.engine = Some(Ok(json!({"version": env!("CARGO_PKG_VERSION"), "protocol": 2, "runtime": "crun"})));
        let d = doctor(&f);
        assert_eq!(status_of(&d, "engine"), "warn", "{d}");
        assert!(d.to_string().contains("speaks protocol 2 and this daemon 3"), "{d}");
    }

    /// S17: the agents' leaf shows in the doctor and never blocks the box.
    #[test]
    fn the_agents_leaf_is_reported_not_gated() {
        let mut f = good();
        f.agents_leaf = Some(json!({"on": true, "leaf": "/sys/fs/cgroup/k2cores.slice/k2-daemon.service/agents", "memoryHigh": "6442450944"}));
        let d = doctor(&f);
        assert_eq!(status_of(&d, "agentsLeaf"), "ok", "{d}");
        f.agents_leaf = Some(json!({"on": false, "why": "the daemon's unit isn't delegated to it"}));
        let d = doctor(&f);
        assert_eq!(status_of(&d, "agentsLeaf"), "warn");
        assert_eq!(d["ready"], true, "a soft finding: {d:#}");
        assert!(d.to_string().contains("--cores-mem-min"), "{d}");
        // Scope mode: no leaf by design, no box prep hint.
        f.agents_leaf = Some(json!({"on": false, "why": "scope mode: the owner turned on root-owned agent scopes", "scopeMode": true}));
        let d = doctor(&f);
        assert_eq!(status_of(&d, "agentsLeaf"), "ok", "{d}");
        assert!(d.to_string().contains("scope mode"), "{d}");
    }

    /// 0.46.16: the doctor says not ok when a restart would crash-loop
    /// (armed, no guard), when agents/ holds none of the live sessions, and
    /// when the daemon's slice hasn't moved yet; none of it gates the box.
    #[test]
    fn the_agents_leaf_reports_an_armed_unit_an_empty_leaf_and_a_stale_slice() {
        let leaf = "/sys/fs/cgroup/k2cores.slice/k2-daemon.service/agents";
        let mut f = good();
        // The live bug: split by 0.46.14, no guard, 12 sessions in daemon/.
        f.agents_leaf = Some(json!({"on": false, "why": k2_core::agents_leaf::UNGUARDED, "guard": "none",
            "live": {"unitProcs": 0, "daemonProcs": 15, "agentProcs": 0, "sessions": 12, "sessionsInLeaf": 0, "misplaced": 12,
                     "controllersOn": ["cpu", "memory", "pids"], "armed": true}}));
        let d = doctor(&f);
        assert_eq!(status_of(&d, "agentsLeaf"), "fail", "{d}");
        assert!(d.to_string().contains("219/CGROUP") && d.to_string().contains("k2-delegate-subgroup.conf"), "{d}");
        assert_eq!(d["ready"], true, "reported, not gated: {d:#}");

        // On, but the sessions sit in daemon/ (the sweep couldn't move them).
        f.agents_leaf = Some(json!({"on": true, "leaf": leaf, "memoryHigh": "max", "guard": "DelegateSubgroup",
            "live": {"unitProcs": 0, "daemonProcs": 15, "agentProcs": 0, "sessions": 12, "sessionsInLeaf": 0, "misplaced": 12,
                     "controllersOn": ["cpu", "memory", "pids"], "armed": false}}));
        let d = doctor(&f);
        assert_eq!(status_of(&d, "agentsLeaf"), "warn", "{d}");
        assert!(d.to_string().contains("agents/ holds none of the agent sessions"), "{d}");

        // Healthy: every session in agents/.
        f.agents_leaf = Some(json!({"on": true, "leaf": leaf, "memoryHigh": "max", "guard": "DelegateSubgroup",
            "unitSlice": "k2cores.slice", "runningSlice": "k2cores.slice",
            "live": {"unitProcs": 0, "daemonProcs": 3, "agentProcs": 30, "sessions": 12, "sessionsInLeaf": 12, "misplaced": 0,
                     "controllersOn": ["cpu", "memory", "pids"], "armed": false}}));
        let d = doctor(&f);
        assert_eq!(status_of(&d, "agentsLeaf"), "ok", "{d}");
        assert!(d.to_string().contains("12 of 12 sessions"), "{d}");
        assert_eq!(status_of(&d, "daemonSlice"), "ok");

        // Slice= changed, the daemon restarted, still in system.slice.
        f.agents_leaf.as_mut().unwrap()["runningSlice"] = json!("system.slice");
        let d = doctor(&f);
        assert_eq!(status_of(&d, "daemonSlice"), "warn", "{d}");
        let row = d["checks"].as_array().unwrap().iter().find(|c| c["id"] == "daemonSlice").unwrap().to_string();
        assert!(row.contains("only after a reboot") && row.contains("reboot the box tonight"), "{row}");
        assert!(!row.contains("stop and start of") && !row.contains("then start it"), "never a stop and start: {row}");
        assert_eq!(d["ready"], true);
        let o = PrepareOpts { runtime: OciRuntime::Crun, cores_mem_min_mib: Some(768), budget: None };
        let n = prepare_notes(&o, &d).unwrap();
        assert_eq!(n.as_array().unwrap().len(), 2, "{n}");
        assert!(n[1].as_str().unwrap().starts_with("Reboot the box"), "{n}");
        assert_eq!(apply_offer(&o, &d), Some("reboot_tonight"), "the slice moved: a reboot, never a stop and start");
        assert_eq!(prepare_notes(&PrepareOpts { cores_mem_min_mib: None, ..o.clone() }, &d), None, "no cores floor, nothing to say");
        assert_eq!(apply_offer(&PrepareOpts { cores_mem_min_mib: None, ..o.clone() }, &d), None);
        f.agents_leaf.as_mut().unwrap()["runningSlice"] = json!("k2cores.slice");
        assert_eq!(apply_offer(&o, &doctor(&f)), Some("restart"), "the slice is where the unit says: a restart applies the guard");
    }

    /// The daemon and the root helper agree on the guard's names.
    #[test]
    fn the_restart_guard_names_match_the_helper() {
        assert_eq!(k2_core::agents_leaf::CLEAR_MARK, k2_root_proto::apps::CLEAR_MARK);
        assert_eq!(k2_core::agents_leaf::GUARD_DROPIN, k2_root_proto::apps::DAEMON_SUBGROUP_DROPIN_FILE);
        assert_eq!(k2_core::agents_leaf::DAEMON_LEAF, k2_root_proto::apps::DAEMON_LEAF);
        for v in [None, Some(249), Some(255)] {
            let g = k2_core::agents_leaf::guard_from_dropin(&k2_root_proto::apps::daemon_subgroup_dropin(v));
            assert_ne!(g, k2_core::agents_leaf::Guard::None, "{v:?}");
        }
    }

    #[test]
    fn a_prepared_box_is_ready_and_warnings_dont_block() {
        let d = doctor(&good());
        assert_eq!(d["ready"], true, "{d:#}");
        assert_eq!(d["blocking"], json!([]), "nothing blocks a ready box");
        assert_eq!(d["runtime"], "crun");
        assert_eq!(status_of(&d, "podman"), "ok");
        assert_eq!(status_of(&d, "nft"), "ok");
        assert_eq!(status_of(&d, "engine"), "warn");
        assert_eq!(status_of(&d, "coresSlice"), "warn");
        for id in [
            "platform",
            "helper",
            "kernel",
            "cgroupV2",
            "systemd",
            "pasta",
            "ociRuntime",
            "conmon",
            "appUser",
            "subid",
            "linger",
            "delegation",
            "ioCost",
            "reservedPorts",
            "processUnit",
            "mac",
            "ptraceScope",
            "ownerConfirm",
        ] {
            assert_eq!(status_of(&d, id), "ok", "{id}");
        }
    }

    #[test]
    fn each_gate_failure_makes_the_box_not_ready() {
        type Edit = fn(&mut Facts);
        let cases: &[(&str, Edit)] = &[
            ("platform", |f| f.linux = false),
            ("helper", |f| f.helper_protocol = 5),
            ("helper", |f| f.helper_kind = Some(Kind::Missing)),
            ("kernel", |f| f.kernel = Some("5.4.0-150-generic".into())),
            ("cgroupV2", |f| f.cgroup2 = None),
            ("systemd", |f| f.systemd = Some("245".into())),
            ("podman", |f| {
                f.helper_status.as_mut().unwrap()["engine"]["podman"] = json!("4.9.3")
            }),
            ("pasta", |f| {
                f.helper_status.as_mut().unwrap()["engine"]["pasta"] = json!(false)
            }),
            (
                "appUser",
                |f| {
                    f.helper_status.as_mut().unwrap()["user"] =
                        json!({"exists": true, "ok": false, "problem": "k2app has a login shell"})
                },
            ),
            ("subid", |f| {
                f.helper_status.as_mut().unwrap()["subid"] = json!({"ok": false})
            }),
            ("linger", |f| {
                f.helper_status.as_mut().unwrap()["linger"] = json!(false)
            }),
            ("delegation", |f| {
                f.helper_status.as_mut().unwrap()["delegate"] = json!("drift")
            }),
            ("reservedPorts", |f| {
                f.helper_status.as_mut().unwrap()["reservedPorts"]["covered"] = json!(false)
            }),
            ("nft", |f| {
                f.helper_status.as_mut().unwrap()["nft"]["current"] = json!(false)
            }),
            ("processUnit", |f| {
                f.helper_status.as_mut().unwrap()["processUnit"] = json!("missing")
            }),
            // AppArmor on, k2-app not applied: Apps would start without MAC.
            ("mac", |f| {
                f.helper_status.as_mut().unwrap()["mac"] =
                    json!({"lsm": "apparmor", "applied": false, "loaded": null, "profile": "missing", "marker": "missing", "processDropin": "missing"})
            }),
            ("mac", |f| {
                f.helper_status.as_mut().unwrap()["mac"]["loaded"] = json!("complain");
                f.helper_status.as_mut().unwrap()["mac"]["applied"] = json!(false);
            }),
            // An older helper that doesn't report it: unknown, not ready.
            ("mac", |f| {
                f.helper_status.as_mut().unwrap().as_object_mut().unwrap().remove("mac");
            }),
            ("ociRuntime", |f| {
                f.helper_status.as_mut().unwrap()["engine"]["runtime"] = json!("youki");
            }),
            ("boxPrep", |f| f.helper_status = None),
        ];
        for (id, edit) in cases {
            let mut f = good();
            edit(&mut f);
            let d = doctor(&f);
            assert_eq!(d["ready"], false, "{id}: {d:#}");
            let st = status_of(&d, id);
            assert!(st == "fail" || st == "unknown", "{id}: {st}");
            // 0.46.16: the failing gate row is named in `blocking`.
            let blocking: Vec<&str> = d["blocking"].as_array().expect("blocking").iter().map(|b| b.as_str().unwrap()).collect();
            assert!(blocking.contains(id), "{id} in blocking: {blocking:?}");
        }
    }

    /// Smoke r6: `k2 app doctor` on macOS listed the Linux box-prep fixes
    /// (helper, kernel, Podman, k2app, nft…). Off Linux only the platform
    /// row and the process engine show, and no row offers `k2 app box
    /// prepare`.
    #[test]
    fn off_linux_only_what_applies_is_shown() {
        let mut f = Facts { linux: false, apps_on: true, ..Facts::default() };
        let d = doctor(&f);
        let ids: Vec<&str> = d["checks"].as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap()).collect();
        assert_eq!(ids, vec!["platform", "processEngine"], "{d:#}");
        assert_eq!(d["ready"], false);
        assert_eq!(status_of(&d, "platform"), "fail");
        assert!(d["checks"][0]["detail"].as_str().unwrap().contains("Linux boxes only"), "{d:#}");
        assert!(!d.to_string().contains("box prepare"), "no Linux fix off Linux: {d:#}");
        assert!(!d.to_string().contains("root-helper"), "{d:#}");
        f.process_engine = true;
        let d = doctor(&f);
        assert_eq!(status_of(&d, "processEngine"), "warn", "{d:#}");
    }

    #[test]
    fn soft_findings_warn_without_blocking() {
        let mut f = good();
        f.helper_status.as_mut().unwrap()["ioCost"] =
            json!({"available": false, "enabled": false, "devices": []});
        f.ptrace_scope = Some("0".into());
        f.userns_restricted = Some("1".into());
        f.headless_confirm = Some(false);
        f.delegated = Some("memory pids".into());
        f.helper_status.as_mut().unwrap()["engine"]["runtime"] = J::Null;
        let d = doctor(&f);
        assert_eq!(d["ready"], true, "{d:#}");
        for id in [
            "ioCost",
            "ptraceScope",
            "usernsRestricted",
            "ownerConfirm",
            "delegation",
            "ociRuntime",
        ] {
            assert_eq!(status_of(&d, id), "warn", "{id}");
        }
        assert_eq!(d["runtimeRecorded"], false);
        // A youki box records youki as active.
        let mut f = good();
        f.helper_status.as_mut().unwrap()["engine"]["runtime"] = json!("youki");
        f.helper_status.as_mut().unwrap()["engine"]["youki"] = json!("0.5.3");
        let d = doctor(&f);
        assert_eq!(d["runtime"], "youki");
        assert_eq!(status_of(&d, "ociRuntime"), "ok");
        // SELinux boxes: Podman's labels are the MAC layer. No MAC at all:
        // a warning (the rest of the floor still holds), never a block.
        let mut f = good();
        f.helper_status.as_mut().unwrap()["mac"] = json!({"lsm": "selinux", "applied": true});
        assert_eq!(status_of(&doctor(&f), "mac"), "ok");
        f.helper_status.as_mut().unwrap()["mac"] = json!({"lsm": "none", "applied": false});
        let d = doctor(&f);
        assert_eq!(status_of(&d, "mac"), "warn");
        assert_eq!(d["ready"], true);
    }

    #[test]
    fn helper_status_is_asked_only_at_protocol_6() {
        let asked = RefCell::new(0);
        let mut st = RootHelperState::missing();
        st.kind = Kind::Root;
        st.protocol = 5;
        let mut f = Facts { linux: true, ..Facts::default() };
        apply_helper_status(&mut f, &st, |_| {
            *asked.borrow_mut() += 1;
            Ok("{}".into())
        });
        assert_eq!(*asked.borrow(), 0);
        st.protocol = 6;
        apply_helper_status(&mut f, &st, |a| {
            assert_eq!(a, ["apps", "status"]);
            *asked.borrow_mut() += 1;
            Err("sudo: a password is required".into())
        });
        assert_eq!(*asked.borrow(), 1);
        assert!(f.helper_status_error.is_some());
        assert_eq!(status_of(&doctor(&f), "helperStatus"), "fail");
    }

    #[test]
    fn plan_order_and_options() {
        let base = PrepareOpts {
            runtime: OciRuntime::Crun,
            cores_mem_min_mib: None,
            budget: None,
        };
        let p: Vec<String> = plan(&base).iter().map(|a| a.join(" ")).collect();
        assert_eq!(
            p,
            vec![
                "apps packages install",
                "apps ensure-user",
                "apps subid",
                "apps delegate on",
                "apps linger on",
                "apps reserve-ports on",
                "apps io-cost on",
                "apps nft apply 38600-38899 38900-38999 5432-5449",
                "apps process-unit on",
                "apps apparmor on",
                "apps runtime crun",
            ]
        );
        // Every planned argv is on the helper's catalog.
        for argv in plan(&PrepareOpts {
            runtime: OciRuntime::Youki,
            cores_mem_min_mib: Some(768),
            budget: Some((4096, 4096)),
        }) {
            let r: Vec<&str> = argv.iter().map(String::as_str).collect();
            assert!(k2_root_proto::Verb::parse(&r).is_ok(), "{argv:?}");
        }
        let y: Vec<String> = plan(&PrepareOpts {
            runtime: OciRuntime::Youki,
            cores_mem_min_mib: Some(768),
            budget: Some((4096, 512)),
        })
        .iter()
        .map(|a| a.join(" "))
        .collect();
        assert_eq!(y[1], "apps packages install-youki");
        assert!(y.contains(&"apps runtime youki".to_string()));
        assert_eq!(y[y.len() - 2], "apps cores-slice 768");
        assert_eq!(y[y.len() - 1], "apps budget 4096 512");
    }

    #[test]
    fn prepare_stops_at_the_first_failure() {
        let seen = RefCell::new(Vec::new());
        let o = PrepareOpts {
            runtime: OciRuntime::Crun,
            cores_mem_min_mib: None,
            budget: None,
        };
        let r = prepare_with(&o, |a| {
            seen.borrow_mut().push(a.join(" "));
            if a[1] == "subid" {
                Err("refused: k2app's subordinate range overlaps another user's".into())
            } else {
                Ok(r#"{"changed":true}"#.into())
            }
        });
        let e = r.unwrap_err();
        assert_eq!(e["failedStep"], "apps subid");
        assert_eq!(seen.borrow().len(), 3, "nothing after the failed step ran");
        assert_eq!(e["steps"][2]["ok"], false);
        assert_eq!(e["steps"][0]["result"]["changed"], true);
        let ok = prepare_with(&o, |_| Ok("{}".into())).unwrap();
        assert_eq!(ok["steps"].as_array().unwrap().len(), plan(&o).len());
    }

    #[test]
    fn only_the_owner_prepares() {
        assert!(may_prepare(&Who::Owner).is_ok());
        assert!(may_prepare(&Who::Login {
            username: "o".into(),
            role: Role::Owner
        })
        .is_ok());
        for w in [
            Who::Login {
                username: "a".into(),
                role: Role::Admin,
            },
            Who::Login {
                username: "m".into(),
                role: Role::Member,
            },
            Who::Agent {
                project_id: "p".into(),
                session_id: "s".into(),
            },
            Who::Shell {
                project_id: "p".into(),
                session_id: "s".into(),
            },
            Who::Wrong,
            Who::Invalid,
        ] {
            let e = may_prepare(&w).unwrap_err();
            assert_eq!(e.status, 403, "{w:?}");
        }
    }

    /// 0.46.3: an agent's passport reaches `/cli/app/box/prepare` (the
    /// allowlist), and the handler lets it through for `--dry-run` only;
    /// the apply stays the owner's. Engine install and Podman removal stay
    /// off the allowlist.
    #[test]
    fn an_agent_may_dry_run_prepare_but_never_apply_it() {
        assert!(crate::session_token::is_agent_verb("/cli/app/box/prepare"), "a passport reaches the dry run");
        assert!(crate::session_token::is_agent_verb("/cli/app/box"));
        assert!(!crate::session_token::is_agent_verb("/cli/app/engine/install"));
        assert!(!crate::session_token::is_agent_verb("/cli/app/box/podman/uninstall"));
        let agent = Who::Agent { project_id: "p".into(), session_id: "s".into() };
        let v = prepare_route(&agent, &json!({"dryRun": true})).ok().expect("an agent's dry run answers");
        assert_eq!(v["dryRun"], true);
        assert_eq!(v["changed"], false);
        assert!(v["steps"].as_array().is_some_and(|s| !s.is_empty()), "{v}");
        for body in [json!({}), json!({"dryRun": false}), json!({"installPodman": true})] {
            let e = prepare_route(&agent, &body).unwrap_err();
            assert_eq!((e.code, e.status), ("owner_only", 403), "{body}");
            assert!(e.hint.contains("--dry-run"), "the refusal teaches the dry run: {}", e.hint);
        }
    }

    #[test]
    fn the_doctor_reports_the_switches_and_the_process_engine_row() {
        let mut f = good();
        let d = doctor(&f);
        assert_eq!(d["apps"], true);
        assert_eq!(d["processEngine"], false);
        assert_eq!(status_of(&d, "processEngine"), "ok");
        assert_eq!(d["ready"], true, "the process engine row is never a readiness gate");
        f.process_engine = true;
        let d = doctor(&f);
        assert_eq!(d["processEngine"], true);
        assert_eq!(status_of(&d, "processEngine"), "warn");
        assert_eq!(d["ready"], true);
    }

    #[test]
    fn opts_parse_strictly() {
        assert_eq!(
            parse_opts(&json!({})).ok().unwrap().runtime,
            OciRuntime::Crun
        );
        assert_eq!(
            parse_opts(&json!({"runtime": "youki"}))
                .ok()
                .unwrap()
                .runtime,
            OciRuntime::Youki
        );
        for bad in [
            json!({"runtime": "runc"}),
            json!({"runtime": "/usr/bin/crun"}),
            json!({"appsMemMaxMib": 4096}),
        ] {
            assert!(parse_opts(&bad).is_err(), "{bad}");
        }
        let o = parse_opts(
            &json!({"coresMemMinMib": 768, "appsMemMaxMib": 4096, "appsTasksMax": 4096}),
        )
        .ok()
        .unwrap();
        assert_eq!(o.cores_mem_min_mib, Some(768));
        assert_eq!(o.budget, Some((4096, 4096)));
    }

    #[test]
    fn boot_reapply_only_on_a_prepared_box_and_only_what_drifted() {
        assert!(reapply_plan(None).is_empty());
        assert!(reapply_plan(Some(&json!({"user": {"exists": false}}))).is_empty());
        assert!(
            reapply_plan(Some(&good_status())).is_empty(),
            "nothing drifted"
        );
        let mut s = good_status();
        s["nft"]["current"] = json!(false);
        s["ioCost"]["enabled"] = json!(false);
        s["reservedPorts"]["covered"] = json!(false);
        let p: Vec<String> = reapply_plan(Some(&s)).iter().map(|a| a.join(" ")).collect();
        assert_eq!(
            p,
            vec![
                "apps nft apply 38600-38899 38900-38999 5432-5449",
                "apps reserve-ports on",
                "apps io-cost on"
            ]
        );
        // Reserved ports only come back if box prep wrote the file.
        s["reservedPorts"]["file"] = json!(false);
        s["ioCost"]["available"] = json!(false);
        let p: Vec<String> = reapply_plan(Some(&s)).iter().map(|a| a.join(" ")).collect();
        assert_eq!(p, vec!["apps nft apply 38600-38899 38900-38999 5432-5449"]);
        // The k2-app profile not loaded after a boot: load it again; never
        // on a box whose LSM isn't AppArmor.
        let mut s = good_status();
        s["mac"]["applied"] = json!(false);
        let p: Vec<String> = reapply_plan(Some(&s)).iter().map(|a| a.join(" ")).collect();
        assert_eq!(p, vec!["apps apparmor on"]);
        s["mac"] = json!({"lsm": "none", "applied": false});
        assert!(reapply_plan(Some(&s)).is_empty());
        // Every re-apply verb is open (a tightening) on the helper's table,
        // except the band table: since 0.46.11 (protocol 15) it loosens a
        // per-App table, so it is the daemon's own call (which this is).
        for argv in reapply_plan(Some(&{
            let mut s = good_status();
            s["nft"]["current"] = json!(false);
            s["ioCost"]["enabled"] = json!(false);
            s["reservedPorts"]["covered"] = json!(false);
            s
        })) {
            let r: Vec<&str> = argv.iter().map(String::as_str).collect();
            let want = if argv.last().map(String::as_str) == Some("5432-5449") {
                k2_root_proto::Class::Daemon
            } else {
                k2_root_proto::Class::Open
            };
            assert_eq!(k2_root_proto::Verb::parse(&r).unwrap().class(), want, "{argv:?}");
        }
    }

    /// 0.46.16: nothing box prep runs (the owner's prepare, the automatic
    /// prep, which runs the same plan, and the boot re-apply) stops, starts,
    /// restarts or kills a unit. A stop then start of the daemon while its
    /// agents live fails to start it once its slice moved; K2 leaves the
    /// restart (and the reboot for the slice) to the owner.
    #[test]
    fn box_prep_never_stops_or_starts_a_unit() {
        let mut drift = good_status();
        drift["nft"]["current"] = json!(false);
        drift["ioCost"]["enabled"] = json!(false);
        drift["reservedPorts"]["covered"] = json!(false);
        drift["mac"]["applied"] = json!(false);
        drift["coresSlice"] = json!({"present": true, "memoryMin": "768M", "daemonUnits": ["k2-daemon.service"],
                                     "daemonGuard": {"k2-daemon.service": "missing"}});
        let mut all = reapply_plan(Some(&drift));
        assert!(all.iter().any(|a| a.join(" ") == "apps cores-slice 768"), "{all:?}");
        for runtime in [OciRuntime::Crun, OciRuntime::Youki] {
            all.extend(plan(&PrepareOpts { runtime, cores_mem_min_mib: Some(768), budget: Some((4096, 4096)) }));
            all.extend(super::super::podman_install::plan_with_install(plan(&PrepareOpts { runtime, cores_mem_min_mib: Some(768), budget: None })));
        }
        for argv in &all {
            for bad in ["stop", "start", "restart", "try-restart", "kill", "reboot", "systemctl"] {
                assert!(!argv.iter().any(|a| a == bad), "{argv:?} would {bad} a unit");
            }
            assert_ne!(argv.first().map(String::as_str), Some("creds"), "{argv:?}: creds restart restarts units");
            assert_ne!(argv.first().map(String::as_str), Some("daemon"), "{argv:?}: the daemon's own unit verbs");
        }
    }

    /// 0.46.16, the repair path: a box prepared before the restart guard
    /// gets it at the next boot, from its own floor.
    #[test]
    fn boot_reapply_adds_the_daemons_restart_guard() {
        let mut s = good_status();
        s["coresSlice"] = json!({"present": true, "memoryMin": "768M", "daemonUnits": ["k2-daemon.service"],
                                 "daemonGuard": {"k2-daemon.service": "missing"}});
        let p: Vec<String> = reapply_plan(Some(&s)).iter().map(|a| a.join(" ")).collect();
        assert_eq!(p, vec!["apps cores-slice 768"]);
        s["coresSlice"]["daemonGuard"]["k2-daemon.service"] = json!("drift");
        assert_eq!(reapply_plan(Some(&s)).len(), 1);
        s["coresSlice"]["daemonGuard"]["k2-daemon.service"] = json!("ok");
        assert!(reapply_plan(Some(&s)).is_empty());
        // An older helper (no daemonGuard) or no floor: nothing.
        s["coresSlice"]["daemonGuard"] = J::Null;
        assert!(reapply_plan(Some(&s)).is_empty());
        s["coresSlice"] = json!({"present": false, "daemonGuard": {}});
        assert!(reapply_plan(Some(&s)).is_empty());
    }

    #[test]
    fn apparmor_without_its_parser_points_at_box_prep() {
        let mut f = good();
        f.helper_status.as_mut().unwrap()["mac"] =
            json!({"lsm": "apparmor", "applied": false, "loaded": null, "profile": "missing", "marker": "missing", "processDropin": "missing", "parser": null});
        let d = doctor(&f);
        assert_eq!(d["ready"], false, "{d:#}");
        let row = d["checks"].as_array().unwrap().iter().find(|c| c["id"] == "mac").unwrap();
        assert_eq!(row["status"], "fail");
        assert!(row["detail"].as_str().unwrap().contains("apparmor_parser isn't installed"), "{row}");
        assert_eq!(row["fix"], PREPARE);
        // Prep installs packages before it loads the profile.
        let p: Vec<String> = plan(&PrepareOpts { runtime: OciRuntime::Crun, cores_mem_min_mib: None, budget: None })
            .iter()
            .map(|a| a.join(" "))
            .collect();
        let pk = p.iter().position(|v| v == "apps packages install").unwrap();
        let aa = p.iter().position(|v| v == "apps apparmor on").unwrap();
        assert!(pk < aa, "{p:?}");
    }

    /// 0.46.3 F5: the doctor's disk line warns below the floor (where, how
    /// much) and never gates readiness; no line off Linux.
    #[test]
    fn the_disk_row_warns_below_the_prep_floor() {
        let gib = 1024 * 1024 * 1024;
        let mut f = good();
        f.disk_free = vec![("/".into(), 40 * gib), ("/var".into(), 4 * gib)];
        let d = doctor(&f);
        assert_eq!(status_of(&d, "disk"), "warn");
        let row = d["checks"].as_array().unwrap().iter().find(|c| c["id"] == "disk").unwrap();
        assert!(row["detail"].as_str().unwrap().starts_with("4.0 GiB free on /var;"), "{row}");
        assert_eq!(d["ready"], true, "a full disk is not a prep gate");
        f.disk_free = vec![("/".into(), 40 * gib), ("/var".into(), 40 * gib)];
        let d = doctor(&f);
        assert_eq!(status_of(&d, "disk"), "ok");
        f.disk_free = vec![];
        assert!(!doctor(&f)["checks"].as_array().unwrap().iter().any(|c| c["id"] == "disk"));
    }

    /// prd-named-pg-clusters-v1 §9a: a protocol-15 helper (`pgnamed`) gets
    /// the per-App table at prepare and on the boot re-apply (until it is
    /// on); an older helper keeps the band, as before.
    #[test]
    fn per_app_db_table_follows_the_helper() {
        use crate::root_helper::{test_seam, Kind, RootHelperState};
        let base = PrepareOpts { runtime: OciRuntime::Crun, cores_mem_min_mib: None, budget: None };
        let nft = |p: &[Vec<String>]| p.iter().map(|a| a.join(" ")).find(|a| a.starts_with("apps nft apply")).unwrap_or_default();
        test_seam::set(None);
        assert_eq!(nft(&plan(&base)), "apps nft apply 38600-38899 38900-38999 5432-5449");
        let mut s = good_status();
        s["nft"] = json!({"table": true, "current": true, "perApp": false});
        assert!(nft(&reapply_plan(Some(&s))).is_empty(), "an older helper: the band table is current");
        let mut st = RootHelperState::missing();
        st.kind = Kind::Root;
        st.protocol = 15;
        st.version_json = Some(json!({"protocol": 15, "namespaces": {"pgnamed": true}}));
        test_seam::set(Some(st.clone()));
        assert_eq!(nft(&plan(&base)), "apps nft apply 38600-38899 38900-38999 per-app");
        assert_eq!(nft(&reapply_plan(Some(&s))), "apps nft apply 38600-38899 38900-38999 per-app");
        s["nft"]["perApp"] = json!(true);
        assert!(nft(&reapply_plan(Some(&s))).is_empty(), "already on the per-App table");
        // Protocol 15 without the flag (another lane's 15): the band.
        st.version_json = Some(json!({"protocol": 15, "namespaces": {}}));
        test_seam::set(Some(st));
        assert_eq!(nft(&plan(&base)), "apps nft apply 38600-38899 38900-38999 5432-5449");
        test_seam::set(None);
        for argv in plan(&base) {
            let r: Vec<&str> = argv.iter().map(String::as_str).collect();
            assert!(k2_root_proto::Verb::parse(&r).is_ok(), "{argv:?}");
        }
        // The gateway rule carries --db only for a protocol-15 helper.
        assert_eq!(
            super::super::guarded::gateway_rule_argv("fb", 38_601, &[8470], Some(&[5434])).join(" "),
            "apps nft app fb 38601 8470 --db 5434"
        );
        assert_eq!(super::super::guarded::gateway_rule_argv("fb", 38_601, &[], Some(&[])).join(" "), "apps nft app fb 38601 --db");
        assert_eq!(super::super::guarded::gateway_rule_argv("fb", 38_601, &[], None).join(" "), "apps nft app fb 38601");
        for a in [
            super::super::guarded::gateway_rule_argv("fb", 38_601, &[8470], Some(&[5432, 5434])),
            super::super::guarded::gateway_rule_argv("fb", 38_601, &[], Some(&[])),
        ] {
            let r: Vec<&str> = a.iter().map(String::as_str).collect();
            assert!(k2_root_proto::Verb::parse(&r).is_ok(), "{a:?}");
        }
    }

    /// 0.47.0 (Rosson 12-05): the readiness row counts the person's own
    /// password (an Owner login's, or Touch ID / Windows Hello where the
    /// computer has one), never the vault password. Bite: count the vault
    /// password in `headless_confirm_from` again and the vault-only box
    /// reads ok.
    #[test]
    fn the_owner_confirm_row_counts_an_owner_login_never_the_vault_password() {
        // A desktop with its own check: no row.
        assert_eq!(headless_confirm_from(true, false, false), None);
        assert_eq!(headless_confirm_from(true, false, true), None);
        // A headless box: an Owner login, and only that.
        assert_eq!(headless_confirm_from(false, true, false), Some(true));
        assert_eq!(headless_confirm_from(false, false, false), Some(false));
        assert_eq!(headless_confirm_from(false, false, true), Some(false), "a vault password alone doesn't count");
        // The warning says so, and its fix makes an Owner login.
        let mut f = good();
        f.headless_confirm = Some(false);
        let d = doctor(&f);
        let row = d["checks"].as_array().unwrap().iter().find(|c| c["id"] == OWNER_CONFIRM).expect("row");
        assert_eq!(row["status"], "warn", "{row}");
        assert!(row["detail"].as_str().unwrap().contains("vault password doesn't count"), "{row}");
        let fix = row["fix"].as_str().unwrap();
        assert!(fix.contains("--role owner") && !fix.contains("vault"), "{row}");
        f.headless_confirm = Some(true);
        let d = doctor(&f);
        assert_eq!(status_of(&d, OWNER_CONFIRM), "ok");
        let row = d["checks"].as_array().unwrap().iter().find(|c| c["id"] == OWNER_CONFIRM).expect("row");
        assert!(!row["detail"].as_str().unwrap().contains("vault password or"), "{row}");
    }
}

