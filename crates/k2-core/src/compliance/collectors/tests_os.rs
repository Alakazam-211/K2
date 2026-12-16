//! B-11 (stretch) tests: the OS reads (`patch.os`, `host.disk_encryption`,
//! `net.firewall`), the root helper client and the in-daemon command
//! runner (build pack §4.5, §4.6, §4.12; §10.1 T-PAT-5–8, T-PAT-12–13,
//! T-ENC-10–25). Every OS command is a fake from the rig; only the runner
//! tests start `/bin/sh`. Neutral names (`alex`, `sales`, `server-01`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use serde_json::{json, Value};

use super::encryption_host::{self, DiskEncryption, Firewall, DISK, FIREWALL, PROVIDER_FIX};
use super::os_reads::{
    self, nft_input_policy_via_helper, os_command_in_daemon, NftFailure, NftRead, OsCommand, OsOutput, ALL_OS_COMMANDS,
    APT_SIMULATE, DNF4_SECURITY, DNF5_SECURITY, FDESETUP_STATUS, LSBLK_DEPENDENCIES, PACMAN_PENDING, PLUTIL_SOFTWARE_UPDATE,
    SOCKETFILTERFW_STATE,
};
use super::patching_os::{OsUpdates, OS_UPDATES};
use super::tests::{evidence, fenced, head, nft_reply, os_key, os_ok, rows, unfenced, Rig, DAY, HOUR};
use crate::compliance::framework::{Collector, EvalCtx, Platform};
use crate::compliance::runner::{Engine, RunOutcome, RunRequest, RunScope};
use crate::compliance::{OwnerLabel, OwnerMode, Status};

const PATCH: &str = "patching.os_updates";
const DISK_ID: &str = "encryption.disk";
const FW: &str = "encryption.firewall";

fn file(root: &Path, abs: &str, body: &str) -> PathBuf {
    let p = root.join(abs.trim_start_matches('/'));
    std::fs::create_dir_all(p.parent().expect("parent")).expect("dir");
    std::fs::write(&p, body).expect("write");
    p
}

fn age(p: &Path, ms_ago: i64) {
    let t = SystemTime::now() - Duration::from_millis(u64::try_from(ms_ago.max(0)).expect("ms"));
    std::fs::File::options().write(true).open(p).expect("open").set_modified(t).expect("mtime");
}

fn fake(rig: &mut Rig, cmd: &OsCommand, out: OsOutput) {
    rig.reads.os.insert(os_key(cmd), out);
}

fn calls(rig: &Rig) -> Vec<OsCommand> {
    rig.reads.os_calls.lock().expect("calls").clone()
}

/// A manual run that keeps its evidence in the store (so `patch.os` can
/// read back its first-seen dates on the next run).
fn stored_run(rig: &Rig) -> RunOutcome {
    Engine::new(rig.env(true), rig.collectors()).run_now(RunRequest::manual("login:alex", RunScope::All)).expect("run")
}

// ── patching.os_updates (§4.5) ───────────────────────────────────────

const APT_SECURITY: &str = "NOTE: This is only a simulation!\n\
      apt-get needs root privileges for real execution.\n\
Reading package lists...\n\
Calculating upgrade...\n\
The following packages will be upgraded:\n\
  libssl3 tzdata\n\
2 upgraded, 0 newly installed, 0 to remove and 0 not upgraded.\n\
Inst libssl3 [3.0.2-0ubuntu1.10] (3.0.2-0ubuntu1.12 Ubuntu:22.04/jammy-security [amd64])\n\
Inst tzdata [2023c-0ubuntu0.22.04.0] (2023c-0ubuntu0.22.04.2 Ubuntu:22.04/jammy-updates [all])\n\
Conf libssl3 (3.0.2-0ubuntu1.12 Ubuntu:22.04/jammy-security [amd64])\n\
Conf tzdata (2023c-0ubuntu0.22.04.2 Ubuntu:22.04/jammy-updates [all])\n";

/// An apt host whose lists were refreshed `days` ago.
fn apt_host(rig: &mut Rig, out: &str, days: i64) {
    let root = rig.reads.sys_root.clone();
    file(&root, "/usr/bin/apt-get", "#!fake");
    let lists = file(&root, "/var/lib/apt/lists/archive.ubuntu.com_ubuntu_dists_jammy_InRelease", "x");
    age(&lists, days * DAY + HOUR);
    fake(rig, &APT_SIMULATE, os_ok(out));
}

/// T-PAT-5: not built here (no package manager), a missing command, a
/// failing one and a timed-out one all read unknown, never an error.
#[test]
fn os_updates_unknown_when_the_os_cant_be_queried() {
    let rig = Rig::new();
    let out = rig.run();
    assert_eq!(head(&out, PATCH).0, Status::Unknown);
    assert!(head(&out, PATCH).1.contains("No supported package manager"), "{}", head(&out, PATCH).1);
    assert!(evidence(&out, "patch.os").error.is_none(), "unknown, not a collector error");

    let mut rig = Rig::new();
    apt_host(&mut rig, APT_SECURITY, 1);
    rig.reads.os.clear();
    let out = rig.run();
    assert_eq!(head(&out, PATCH).0, Status::Unknown);
    assert!(head(&out, PATCH).1.contains("isn't on this server"));
    for bad in [
        OsOutput { exit_code: Some(100), ..OsOutput::default() },
        OsOutput { timed_out: true, ..OsOutput::default() },
        OsOutput { truncated: true, ..OsOutput::default() },
        os_ok("garbage with no summary line"),
    ] {
        fake(&mut rig, &APT_SIMULATE, bad);
        let out = rig.run();
        assert_eq!(head(&out, PATCH).0, Status::Unknown);
        assert!(evidence(&out, "patch.os").error.is_none(), "never a collector error");
    }
    // Not Linux or macOS.
    let mut rig = Rig::new();
    rig.platform = Platform::Windows;
    assert_eq!(head(&rig.run(), PATCH), (Status::Unknown, "This check isn't built for this OS.".to_string()));
}

/// apt: a fresh list with one security update seen today passes; the
/// non-security update doesn't count; T-PAT-7: lists 9 days old read
/// unknown with the days.
#[test]
fn os_updates_apt_fresh_and_stale() {
    let mut rig = Rig::new();
    apt_host(&mut rig, APT_SECURITY, 1);
    let out = rig.run();
    assert_eq!(head(&out, PATCH), (Status::Pass, "1 OS security update pending, none for longer than 14 days.".to_string()));
    let f = &evidence(&out, "patch.os").facts;
    assert_eq!(f["manager"], "apt");
    assert_eq!(f["pendingCount"], 2);
    assert_eq!(f["securityCount"], 1);
    assert_eq!(f["security"][0]["name"], "libssl3");
    assert!(f["firstSeen"]["libssl3"].is_i64());

    let mut rig = Rig::new();
    apt_host(&mut rig, APT_SECURITY, 9);
    let (st, why) = head(&rig.run(), PATCH);
    assert_eq!(st, Status::Unknown);
    assert_eq!(why, "The OS update list was last refreshed 9 days ago, so pending updates can't be told.");

    // No list at all.
    let mut rig = Rig::new();
    file(&rig.reads.sys_root.clone(), "/usr/bin/apt-get", "#!fake");
    fake(&mut rig, &APT_SIMULATE, os_ok(APT_SECURITY));
    assert_eq!(head(&rig.run(), PATCH).0, Status::Unknown);

    // Nothing pending.
    let mut rig = Rig::new();
    apt_host(&mut rig, "Reading package lists...\n0 upgraded, 0 newly installed, 0 to remove and 0 not upgraded.\n", 0);
    assert_eq!(head(&rig.run(), PATCH), (Status::Pass, "No OS security updates are pending.".to_string()));

    // Debian's security suite.
    let mut rig = Rig::new();
    apt_host(
        &mut rig,
        "1 upgraded, 0 newly installed, 0 to remove and 0 not upgraded.\nInst libc6 [2.36-9+deb12u4] (2.36-9+deb12u7 Debian-Security:12/stable-security [amd64])\n",
        2,
    );
    let out = rig.run();
    assert_eq!(evidence(&out, "patch.os").facts["securityCount"], 1);
}

/// T-PAT-6: a security update first seen 20 days ago with `osPatchDays`
/// 14 is a gap naming it. apt has no first-seen date, so it is kept in
/// facts across runs: a run 20 days ago saw it, today's run still does.
#[test]
fn os_updates_gap_after_os_patch_days_kept_across_runs() {
    let mut rig = Rig::new();
    let today = rig.now;
    apt_host(&mut rig, APT_SECURITY, 0);
    rig.now = today - 20 * DAY;
    let first = stored_run(&rig);
    assert_eq!(head(&first, PATCH).0, Status::Pass, "new today (20 days ago)");
    rig.now = today;
    let out = stored_run(&rig);
    let (st, why) = head(&out, PATCH);
    assert_eq!(st, Status::Gap, "{why}");
    assert_eq!(why, "`libssl3` has been pending for 20 days, longer than 14.");
    assert_eq!(evidence(&out, "patch.os").facts["security"][0]["firstSeenFrom"], "check");

    // A wider setting passes the same facts.
    rig.settings.compliance.os_patch_days = 30;
    assert_eq!(head(&stored_run(&rig), PATCH).0, Status::Pass);
}

#[cfg(unix)]
const DNF4_OUT: &str = "FEDORA-2026-1a2b3c4d5e Important/Sec. openssl-libs-1:3.2.2-3.fc40.x86_64\n\
FEDORA-2026-1a2b3c4d5e Important/Sec. openssl-1:3.2.2-3.fc40.x86_64\n";
#[cfg(unix)]
const DNF5_OUT: &str = "Name                   Type     Severity Package                    Issued\n\
FEDORA-2026-9f8e7d6c5b security Moderate glibc-2.40-9.fc41.x86_64 2026-11-20 01:43:40\n";

#[cfg(unix)]
fn dnf_host(rig: &mut Rig, five: bool, days: i64) {
    let root = rig.reads.sys_root.clone();
    let cache = if five { "/var/cache/libdnf5" } else { "/var/cache/dnf" };
    let md = file(&root, &format!("{cache}/fedora-1a2b/repodata/repomd.xml"), "<repomd/>");
    age(&md, days * DAY + HOUR);
    if five {
        file(&root, "/usr/bin/dnf5", "#!fake");
        std::os::unix::fs::symlink("dnf5", root.join("usr/bin/dnf")).expect("link");
    } else {
        file(&root, "/usr/bin/dnf-3", "#!fake");
        std::os::unix::fs::symlink("dnf-3", root.join("usr/bin/dnf")).expect("link");
    }
}

/// dnf4 and dnf5 (picked by what `/usr/bin/dnf` links to), each with its
/// own exact cache-only argv; T-PAT-13: with no cache for the daemon user,
/// `dnf -C` fails and the line reads unknown (dnf is never run without
/// `-C`).
#[cfg(unix)]
#[test]
fn os_updates_dnf4_dnf5_and_no_cache() {
    let mut rig = Rig::new();
    dnf_host(&mut rig, false, 1);
    fake(&mut rig, &DNF4_SECURITY, os_ok(DNF4_OUT));
    let out = rig.run();
    assert_eq!(head(&out, PATCH).0, Status::Pass);
    let f = &evidence(&out, "patch.os").facts;
    assert_eq!((f["manager"].as_str(), f["securityCount"].as_u64()), (Some("dnf4"), Some(2)));
    assert_eq!(f["security"][0]["advisory"], "FEDORA-2026-1a2b3c4d5e");
    let names: Vec<&str> = f["security"].as_array().expect("list").iter().filter_map(|i| i["name"].as_str()).collect();
    assert!(names.contains(&"openssl-libs") && names.contains(&"openssl"), "{names:?}");
    assert_eq!(calls(&rig).iter().map(os_key).collect::<Vec<_>>(), vec!["/usr/bin/dnf -C -q updateinfo list --security"]);

    let mut rig = Rig::new();
    dnf_host(&mut rig, true, 1);
    fake(&mut rig, &DNF5_SECURITY, os_ok(DNF5_OUT));
    let out = rig.run();
    let f = &evidence(&out, "patch.os").facts;
    assert_eq!((f["manager"].as_str(), f["securityCount"].as_u64()), (Some("dnf5"), Some(1)));
    assert_eq!(f["security"][0]["name"], "glibc");
    assert_eq!(calls(&rig).iter().map(os_key).collect::<Vec<_>>(), vec!["/usr/bin/dnf -C -q advisory list --security --updates"]);

    // T-PAT-13: "Cache-only enabled but no cache" exits 1.
    let mut rig = Rig::new();
    dnf_host(&mut rig, false, 1);
    fake(&mut rig, &DNF4_SECURITY, OsOutput { exit_code: Some(1), ..OsOutput::default() });
    let out = rig.run();
    assert_eq!(head(&out, PATCH).0, Status::Unknown);
    assert!(calls(&rig).iter().all(|c| c.args.contains(&"-C")), "never without -C");

    // Output this check doesn't read is unknown, never a pass.
    let mut rig = Rig::new();
    dnf_host(&mut rig, false, 1);
    fake(&mut rig, &DNF4_SECURITY, os_ok("Some new output format nobody parses\n"));
    assert_eq!(head(&rig.run(), PATCH).0, Status::Unknown);
}

/// T-PAT-12: Arch reads unknown; the pending count and cache age are in
/// facts.
#[test]
fn os_updates_arch_reads_unknown_with_count() {
    let mut rig = Rig::new();
    let root = rig.reads.sys_root.clone();
    file(&root, "/usr/bin/pacman", "#!fake");
    let db = file(&root, "/var/lib/pacman/sync/core.db", "x");
    age(&db, 2 * DAY);
    let pending: String = (0..7).map(|i| format!("pkg{i} 1.0-1 -> 1.1-1\n")).collect();
    fake(&mut rig, &PACMAN_PENDING, os_ok(&pending));
    let out = rig.run();
    assert_eq!(head(&out, PATCH), (Status::Unknown, "Arch's package lists don't mark security updates.".to_string()));
    let f = &evidence(&out, "patch.os").facts;
    assert_eq!(f["pendingCount"], 7);
    assert!(f["cacheRefreshedAtMs"].as_i64().is_some_and(|t| rig.now - t >= 2 * DAY - HOUR));
    // `pacman -Qu` exits 1 when nothing is pending: still unknown (Arch).
    fake(&mut rig, &PACMAN_PENDING, OsOutput { exit_code: Some(1), ..OsOutput::default() });
    let out = rig.run();
    assert_eq!(evidence(&out, "patch.os").facts["pendingCount"], 0);
    assert_eq!(head(&out, PATCH).0, Status::Unknown);
}

fn software_update_plist(last: &str, first_offer: &str, extra: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
	<key>LastSuccessfulDate</key>
	<date>{last}</date>
	<key>LastRecommendedMajorOSBundleIdentifier</key>
	<string>com.apple.InstallAssistant.Next</string>
	<key>RecommendedUpdates</key>
	<array>
		<dict>
			<key>Display Name</key>
			<string>macOS 27.2.1</string>
			<key>Display Version</key>
			<string>27.2.1</string>
			<key>Identifier</key>
			<string>MSU_UPDATE_26B131_patch_27.2.1</string>
			<key>Product Key</key>
			<string>MSU_UPDATE_26B131_patch_27.2.1_minor</string>
		</dict>
		<dict>
			<key>Display Name</key>
			<string>macOS Next</string>
			<key>Identifier</key>
			<string>com.apple.InstallAssistant.Next</string>
			<key>Product Key</key>
			<string>MSU_MAJOR</string>
		</dict>
	</array>
	<key>FirstOfferDateDictionary</key>
	<dict>
		<key>MSU_UPDATE_26B131_patch_27.2.1_minor</key>
		<date>{first_offer}</date>
	</dict>
	{extra}
</dict>
</plist>"#
    )
}

fn iso(ms: i64) -> String {
    use chrono::TimeZone;
    chrono::Utc.timestamp_millis_opt(ms).single().expect("time").format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// macOS: no command but `plutil` over the cached plist (never
/// `softwareupdate -l`); first-seen from `FirstOfferDateDictionary`; the
/// major upgrade is left out.
#[test]
fn os_updates_macos_from_the_cached_plist() {
    let mut rig = Rig::new();
    rig.platform = Platform::MacOs;
    let plist = software_update_plist(&iso(rig.now - DAY), &iso(rig.now - 20 * DAY), "");
    fake(&mut rig, &PLUTIL_SOFTWARE_UPDATE, os_ok(&plist));
    let out = rig.run();
    let (st, why) = head(&out, PATCH);
    assert_eq!(st, Status::Gap, "{why}");
    assert_eq!(why, "`macOS 27.2.1` has been pending for 20 days, longer than 14.");
    let f = &evidence(&out, "patch.os").facts;
    assert_eq!(f["securityCount"], 1, "the major upgrade is excluded");
    assert_eq!(f["security"][0]["firstSeenFrom"], "os");

    let plist = software_update_plist(&iso(rig.now - DAY), &iso(rig.now - 3 * DAY), "");
    fake(&mut rig, &PLUTIL_SOFTWARE_UPDATE, os_ok(&plist));
    assert_eq!(head(&rig.run(), PATCH).0, Status::Pass);

    // A scan 9 days ago: unknown.
    let plist = software_update_plist(&iso(rig.now - 9 * DAY - HOUR), &iso(rig.now - 3 * DAY), "");
    fake(&mut rig, &PLUTIL_SOFTWARE_UPDATE, os_ok(&plist));
    assert!(head(&rig.run(), PATCH).1.contains("last refreshed 9 days ago"));

    // Unparseable plist: unknown.
    fake(&mut rig, &PLUTIL_SOFTWARE_UPDATE, os_ok("<plist><dict><key>x</key>"));
    assert_eq!(head(&rig.run(), PATCH).0, Status::Unknown);
}

/// T-PAT-8: each argv is exactly §4.5's table with `LC_ALL=C`; never `apt
/// update`, `apt list`, `checkupdates`, `arch-audit` or `softwareupdate`;
/// dnf always `-C`. On macOS the only commands any B-11 collector runs are
/// `plutil`, `fdesetup` and `socketfilterfw`; on Linux the package
/// manager's and `lsblk`.
#[test]
fn os_commands_are_exactly_the_cache_only_table() {
    let argv = |c: &OsCommand| format!("{} {}", c.program, c.args.join(" "));
    assert_eq!(argv(&APT_SIMULATE), "/usr/bin/apt-get -s -o Debug::NoLocking=1 dist-upgrade");
    assert_eq!(argv(&DNF4_SECURITY), "/usr/bin/dnf -C -q updateinfo list --security");
    assert_eq!(argv(&DNF5_SECURITY), "/usr/bin/dnf -C -q advisory list --security --updates");
    assert_eq!(argv(&PACMAN_PENDING), "/usr/bin/pacman -Qu");
    assert_eq!(argv(&PLUTIL_SOFTWARE_UPDATE), "/usr/bin/plutil -convert xml1 -o - /Library/Preferences/com.apple.SoftwareUpdate.plist");
    assert_eq!(argv(&FDESETUP_STATUS), "/usr/bin/fdesetup status");
    assert_eq!(argv(&LSBLK_DEPENDENCIES), "/usr/bin/lsblk -J -p -s -o NAME,KNAME,TYPE");
    assert_eq!(argv(&SOCKETFILTERFW_STATE), "/usr/libexec/ApplicationFirewall/socketfilterfw --getglobalstate");
    for c in ALL_OS_COMMANDS {
        assert!(c.env.contains(&("LC_ALL", "C")), "{}", argv(c));
        let a = argv(c);
        for banned in ["softwareupdate", "checkupdates", "arch-audit", " update ", " upgrade", "apt list", "apt update", "--refresh", "makecache", "-Sy"] {
            assert!(!format!("{a} ").contains(banned), "{a} contains {banned}");
        }
        if c.program.ends_with("/dnf") {
            assert!(c.args.contains(&"-C"), "{a}");
        }
        assert!(c.program.starts_with('/'), "absolute path");
        assert!(!c.program.contains("sudo") && !c.program.contains("root-helper"), "never root");
    }

    // macOS: exactly plutil, fdesetup and socketfilterfw.
    let mut rig = Rig::new();
    rig.platform = Platform::MacOs;
    rig.run();
    let mut ran: Vec<String> = calls(&rig).iter().map(|c| c.program.to_string()).collect();
    ran.sort();
    assert_eq!(ran, vec!["/usr/bin/fdesetup", "/usr/bin/plutil", "/usr/libexec/ApplicationFirewall/socketfilterfw"]);
    assert_eq!(*rig.reads.nft_calls.lock().expect("n"), 0, "no root helper on macOS");

    // Linux apt host: apt-get and lsblk only.
    let mut rig = Rig::new();
    apt_host(&mut rig, APT_SECURITY, 1);
    file(&rig.reads.sys_root.clone(), "/proc/self/mountinfo", "22 1 0:999 / / rw,relatime shared:1 - ext4 /dev/sda1 rw\n");
    rig.run();
    let mut ran: Vec<String> = calls(&rig).iter().map(argv).collect();
    ran.sort();
    assert_eq!(ran, vec!["/usr/bin/apt-get -s -o Debug::NoLocking=1 dist-upgrade", "/usr/bin/lsblk -J -p -s -o NAME,KNAME,TYPE"]);
}

// ── encryption.disk (§4.6) ───────────────────────────────────────────

/// T-ENC-10, T-ENC-11 and the rest of FileVault's states.
#[test]
fn disk_filevault() {
    let mut rig = Rig::new();
    rig.platform = Platform::MacOs;
    for (out, st) in [
        ("FileVault is On.\n", Status::Pass),
        ("FileVault is Off.\n", Status::Gap),
        ("FileVault is On.\nDecryption in progress: Percent completed = 40\n", Status::Gap),
        ("FileVault is On.\nEncryption in progress: Percent completed = 40\n", Status::Unknown),
        ("Something else\n", Status::Unknown),
    ] {
        fake(&mut rig, &FDESETUP_STATUS, os_ok(out));
        assert_eq!(head(&rig.run(), DISK_ID).0, st, "{out}");
    }
    assert_eq!(head(&rig.run(), DISK_ID).1, "FileVault's status couldn't be read: the command's output wasn't in a form this check reads.");
    rig.reads.os.clear();
    let out = rig.run();
    assert_eq!(head(&out, DISK_ID).0, Status::Unknown, "T-ENC-11: command missing");
    assert!(evidence(&out, "host.disk_encryption").error.is_none(), "unknown, not a collector error");
}

#[cfg(unix)]
const LSBLK_CRYPT: &str = r#"{"blockdevices": [
  {"name": "/dev/mapper/luks-1", "kname": "/dev/dm-0", "type": "crypt", "children": [
    {"name": "/dev/nvme0n1p3", "kname": "/dev/nvme0n1p3", "type": "part", "children": [
      {"name": "/dev/nvme0n1", "kname": "/dev/nvme0n1", "type": "disk"}]}]},
  {"name": "/dev/nvme0n1p1", "kname": "/dev/nvme0n1p1", "type": "part", "children": [
      {"name": "/dev/nvme0n1", "kname": "/dev/nvme0n1", "type": "disk"}]}
]}"#;

#[cfg(unix)]
fn linux_disk(rig: &mut Rig, source: &str, lsblk: Option<&str>) {
    file(
        &rig.reads.sys_root.clone(),
        "/proc/self/mountinfo",
        &format!("22 1 0:999 / / rw,relatime shared:1 - ext4 {source} rw\n23 22 0:998 / /boot rw - vfat /dev/nvme0n1p1 rw\n"),
    );
    match lsblk {
        Some(j) => fake(rig, &LSBLK_DEPENDENCIES, os_ok(j)),
        None => {
            rig.reads.os.remove(&os_key(&LSBLK_DEPENDENCIES));
        }
    }
}

/// Linux: the filesystem holding the K2 folder on a crypt device passes;
/// on a plain partition is a gap; a device lsblk doesn't list, a missing
/// lsblk or no mount info read unknown.
#[cfg(unix)]
#[test]
fn disk_linux_lsblk() {
    let mut rig = Rig::new();
    linux_disk(&mut rig, "/dev/mapper/luks-1", Some(LSBLK_CRYPT));
    let out = rig.run();
    assert_eq!(head(&out, DISK_ID).0, Status::Pass, "{}", head(&out, DISK_ID).1);
    let f = &evidence(&out, "host.disk_encryption").facts;
    assert_eq!(f["types"], json!(["crypt", "part", "disk"]));
    assert_eq!(f["fsType"], "ext4");
    let shown = f.to_string();
    assert!(!shown.contains("nvme0n1") && !shown.contains("luks-1"), "device names aren't kept: {shown}");

    let mut rig = Rig::new();
    linux_disk(&mut rig, "/dev/nvme0n1p1", Some(LSBLK_CRYPT));
    assert_eq!(head(&rig.run(), DISK_ID).0, Status::Gap);

    let mut rig = Rig::new();
    linux_disk(&mut rig, "/dev/sdz9", Some(LSBLK_CRYPT));
    assert_eq!(head(&rig.run(), DISK_ID).0, Status::Unknown, "device not listed");

    let mut rig = Rig::new();
    linux_disk(&mut rig, "/dev/mapper/luks-1", None);
    assert_eq!(head(&rig.run(), DISK_ID).0, Status::Unknown, "lsblk missing");

    let mut rig = Rig::new();
    linux_disk(&mut rig, "/dev/mapper/luks-1", Some("not json"));
    assert_eq!(head(&rig.run(), DISK_ID).0, Status::Unknown);

    let rig = Rig::new();
    let out = rig.run();
    assert_eq!(head(&out, DISK_ID).0, Status::Unknown, "no mountinfo");
    assert!(evidence(&out, "host.disk_encryption").error.is_none(), "unknown, not a collector error");

    // A link to the device (`/dev/mapper/x` → `/dev/dm-0`) matches lsblk's KNAME.
    let mut rig = Rig::new();
    let root = rig.reads.sys_root.clone();
    file(&root, "/dev/dm-0", "");
    std::fs::create_dir_all(root.join("dev/mapper")).expect("dir");
    std::os::unix::fs::symlink("../dm-0", root.join("dev/mapper/data")).expect("link");
    linux_disk(&mut rig, "/dev/mapper/data", Some(LSBLK_CRYPT));
    assert_eq!(head(&rig.run(), DISK_ID).0, Status::Pass);
}

// ── encryption.firewall (§4.6, §4.12) ────────────────────────────────

fn fw(rig: &Rig) -> (Status, String) {
    head(&rig.run(), FW)
}

/// T-ENC-12: an inet input chain with policy drop passes, "policy only;
/// rules not checked". T-ENC-13 / T-ENC-22: no input chain, no legacy
/// filter, no provider ack is a gap.
#[test]
fn firewall_drop_passes_and_none_is_a_gap() {
    let mut rig = Rig::new();
    rig.reads.nft = nft_reply(&[("inet", "filter", "input", "drop")], &[], &[]);
    assert_eq!(fw(&rig), (Status::Pass, "Default-deny input policy found (policy only; rules not checked).".to_string()));
    // iptables-nft: ip and ip6 filter INPUT, both drop.
    rig.reads.nft = nft_reply(&[("ip", "filter", "INPUT", "drop"), ("ip6", "filter", "INPUT", "drop")], &[], &[]);
    assert_eq!(fw(&rig).0, Status::Pass);

    rig.reads.nft = nft_reply(&[], &[], &[]);
    assert_eq!(fw(&rig), (Status::Gap, "No input firewall found on this server.".to_string()));
    rig.reads.nft = nft_reply(&[], &["nat"], &["mangle"]);
    assert_eq!(fw(&rig).0, Status::Gap, "T-ENC-22: legacy files list no filter");
}

/// T-ENC-18 and the family rule: an IPv4 drop next to an IPv6 accept is
/// a gap naming ip6; an IPv4 drop with no IPv6 chain at all never passes
/// either. A policy this check can't read is unknown.
#[test]
fn firewall_every_family_must_drop() {
    let mut rig = Rig::new();
    rig.reads.nft = nft_reply(&[("ip", "filter", "INPUT", "drop"), ("ip6", "filter", "INPUT", "accept")], &[], &[]);
    let (st, why) = fw(&rig);
    assert_eq!(st, Status::Gap);
    assert!(why.contains("`ip6`") && why.contains("`filter`"), "{why}");
    assert!(!why.contains("`ip` "), "names only the accepting family: {why}");

    rig.reads.nft = nft_reply(&[("ip", "filter", "INPUT", "drop")], &[], &[]);
    let (st, why) = fw(&rig);
    assert_ne!(st, Status::Pass, "IPv6 unfiltered: {why}");
    assert_eq!(st, Status::Gap);
    assert!(why.contains("IPv6"), "{why}");
    rig.reads.nft = nft_reply(&[("ip6", "filter", "INPUT", "drop")], &[], &[]);
    assert_eq!(fw(&rig).0, Status::Gap, "IPv4 unfiltered");
    // ...unless the missing family has legacy rules this check can't read.
    rig.reads.nft = nft_reply(&[("ip", "filter", "INPUT", "drop")], &[], &["filter"]);
    assert_eq!(fw(&rig).0, Status::Unknown);

    // Two inet chains, one accept: gap.
    rig.reads.nft = nft_reply(&[("inet", "filter", "input", "drop"), ("inet", "firewalld", "filter_INPUT", "accept")], &[], &[]);
    assert_eq!(fw(&rig).0, Status::Gap);
    rig.reads.nft = nft_reply(&[("inet", "filter", "input", "other")], &[], &[]);
    assert_eq!(fw(&rig).0, Status::Unknown);
}

/// Steward 11-26: with IPv6 turned off on the host (`disable_ipv6` is 1),
/// an IPv4 drop with no IPv6 chain passes on IPv4 alone and says so; the
/// facts record it. With IPv6 on, or the file missing or unreadable, the
/// same host is a gap. An IPv6 chain that accepts is still a gap.
#[test]
fn firewall_ipv6_off_excuses_only_a_missing_ipv6_chain() {
    let v4_only = || nft_reply(&[("ip", "filter", "INPUT", "drop")], &[], &[]);

    let mut rig = Rig::new();
    file(&rig.reads.sys_root.clone(), encryption_host::DISABLE_IPV6, "1\n");
    rig.reads.nft = v4_only();
    let out = rig.run();
    assert_eq!(
        head(&out, FW),
        (Status::Pass, "Default-deny input policy found (policy only; rules not checked). IPv6 is turned off on this host.".to_string())
    );
    assert_eq!(evidence(&out, "net.firewall").facts["ipv6Disabled"], json!(true));
    // Only a missing chain is excused: an IPv6 accept still counts.
    rig.reads.nft = nft_reply(&[("ip", "filter", "INPUT", "drop"), ("ip6", "filter", "INPUT", "accept")], &[], &[]);
    assert_eq!(fw(&rig).0, Status::Gap);

    // IPv6 on.
    let mut rig = Rig::new();
    file(&rig.reads.sys_root.clone(), encryption_host::DISABLE_IPV6, "0\n");
    rig.reads.nft = v4_only();
    let out = rig.run();
    let (st, why) = head(&out, FW);
    assert_eq!(st, Status::Gap);
    assert!(why.contains("No IPv6 input chain") && !why.contains("turned off"), "{why}");
    assert_eq!(evidence(&out, "net.firewall").facts["ipv6Disabled"], json!(false));

    // The file missing, or unreadable (a folder in its place): IPv6 counts as on.
    let mut rig = Rig::new();
    rig.reads.nft = v4_only();
    assert_eq!(fw(&rig).0, Status::Gap, "file missing");
    let root = rig.reads.sys_root.clone();
    std::fs::create_dir_all(root.join(encryption_host::DISABLE_IPV6.trim_start_matches('/'))).expect("dir");
    let out = rig.run();
    assert_eq!(head(&out, FW).0, Status::Gap, "file unreadable");
    assert_eq!(evidence(&out, "net.firewall").facts["ipv6Disabled"], json!(false));
}

/// T-ENC-19: no nftables input chain and a legacy `filter` table (in
/// either file) reads unknown, not gap; facts keep table names only.
#[test]
fn firewall_iptables_legacy_reads_unknown() {
    let mut rig = Rig::new();
    for (v4, v6) in [(&["filter", "nat"][..], &[][..]), (&[][..], &["filter"][..])] {
        rig.reads.nft = nft_reply(&[], v4, v6);
        let out = rig.run();
        assert_eq!(head(&out, FW), (Status::Unknown, "This server has iptables-legacy rules, which this check can't read.".to_string()));
        let f = &evidence(&out, "net.firewall").facts;
        assert_eq!(f["nft"]["legacy"]["ipv4"], json!(v4));
        assert_eq!(f["nft"]["legacy"]["ipv6"], json!(v6));
    }
}

/// T-ENC-23: K2's own `inet k2app` table never counts as an input
/// firewall; a chain with another hook is never counted either.
#[test]
fn firewall_k2app_never_counts() {
    let mut rig = Rig::new();
    rig.reads.nft = nft_reply(&[("inet", "k2app", "k2app_v6", "drop")], &[], &[]);
    assert_eq!(fw(&rig).0, Status::Gap);
    rig.reads.nft = NftRead::Reply(json!({"chains": [{"family": "inet", "table": "k2app", "chain": "output", "hook": "output", "policy": "accept"}], "legacy": {"ipv4": [], "ipv6": []}, "bytes": 99}));
    assert_eq!(fw(&rig), (Status::Gap, "No input firewall found on this server.".to_string()));
    // bridge or netdev families never count.
    rig.reads.nft = NftRead::Reply(json!({"chains": [{"family": "bridge", "table": "f", "chain": "input", "hook": "input", "policy": "drop"}], "legacy": {"ipv4": [], "ipv6": []}}));
    assert_eq!(fw(&rig).0, Status::Gap);
}

/// T-ENC-16, T-ENC-21 (collector side), T-ENC-17 (collector side): an
/// older helper, no helper, and each failure of the op read unknown, never
/// an error.
#[test]
fn firewall_helper_problems_read_unknown() {
    let mut rig = Rig::new();
    for (read, want) in [
        (NftRead::HelperTooOld, "The root helper on this server is older than this check."),
        (NftRead::NoHelper, "The root helper isn't installed on this server, so its firewall can't be read."),
        (NftRead::Unavailable, "The firewall read isn't available on this build."),
        (NftRead::Failed(NftFailure::Truncated), "The firewall's chain list is over the 64 KiB read limit, so it couldn't be read."),
        (NftRead::Failed(NftFailure::Timeout), "Reading the firewall timed out."),
        (NftRead::Failed(NftFailure::NftMissing), "nft isn't installed on this server, so its firewall can't be read."),
        (NftRead::Failed(NftFailure::NotDaemon), "The root helper refused the firewall read (this daemon isn't the one it serves)."),
        (NftRead::Failed(NftFailure::Other), "The firewall couldn't be read."),
        // A reply without the chain list is unreadable, never "no chain".
        (NftRead::Reply(json!({"legacy": {"ipv4": [], "ipv6": []}})), "The firewall couldn't be read."),
    ] {
        rig.reads.nft = read;
        let out = rig.run();
        assert_eq!(head(&out, FW), (Status::Unknown, want.to_string()));
        assert!(evidence(&out, "net.firewall").error.is_none(), "unknown, not a collector error");
    }
}

/// T-ENC-14, T-ENC-15: the macOS app firewall never passes: on is
/// unknown, off is gap.
#[test]
fn firewall_macos_app_firewall_never_passes() {
    let mut rig = Rig::new();
    rig.platform = Platform::MacOs;
    fake(&mut rig, &SOCKETFILTERFW_STATE, os_ok("Firewall is enabled. (State = 1)\n"));
    assert_eq!(
        fw(&rig),
        (Status::Unknown, "The macOS app firewall is on. It filters apps, not ports, so it doesn't show a default-deny firewall.".to_string())
    );
    fake(&mut rig, &SOCKETFILTERFW_STATE, os_ok("Firewall is blocking all non-essential incoming connections. (State = 2)\n"));
    assert_eq!(fw(&rig).0, Status::Unknown);
    fake(&mut rig, &SOCKETFILTERFW_STATE, os_ok("Firewall is disabled. (State = 0)\n"));
    assert_eq!(fw(&rig), (Status::Gap, "The macOS app firewall is off.".to_string()));
    rig.reads.os.clear();
    assert_eq!(fw(&rig).0, Status::Unknown);
}

const VIEW: &str = "sha256:1111111111111111111111111111111111111111111111111111111111111111";

fn provider_ack(hash: &str) -> Value {
    json!({
        "managedBy": "k2",
        "upstream": {"hash": hash, "provider": "ovh", "appliedAt": 1_795_000_000, "recordedAt": 1_795_000_060, "by": "alex"},
        "viewHash": VIEW,
        "open": [{"port": 8443, "label": "admin"}],
    })
}

/// T-ENC-24: a hosted server whose provider applied the firewall (K2
/// Web's ack matches the current view), no input chain on the host and an
/// unfenced agent: unknown, self-reported, owner `alakazam`, "Self-reported
/// by the Owner" with who and when, the host result in facts. A stale ack
/// is ignored (the host result, gap). A matching ack on a host with an
/// inet drop chain passes on the host result; the ack is only in facts.
#[test]
fn firewall_provider_ack_is_self_reported_and_never_passes() {
    let mut rig = Rig::new();
    rig.mode = OwnerMode::Hosted;
    let db = rig.db();
    rig.project(&db, "ws_sales", "sales", "/srv/agents/sales");
    rig.fences = Some(vec![unfenced("ws_sales")]);
    rig.reads.nft = nft_reply(&[], &[], &[]);
    rig.reads.firewall = Some(provider_ack(VIEW));
    let out = rig.run();
    let row = rows(&out, FW).into_iter().next().expect("row");
    assert_eq!(row.status, Status::Unknown, "{}", row.reason);
    assert!(row.self_reported, "labelled self-reported");
    assert!(row.reason.contains("Firewall applied at the provider (`ovh`)"), "{}", row.reason);
    let web = format!("recorded by {} Web; not checked from this server", crate::brand::PRODUCT_NAME);
    assert!(row.reason.contains(&web), "{}", row.reason);
    assert!(row.reason.contains("Self-reported by the Owner (`alex`, 2026-11-18)."), "{}", row.reason);
    assert_eq!(row.fix.as_deref(), Some(PROVIDER_FIX));
    assert_eq!(FIREWALL.owner_label(OwnerMode::Hosted), OwnerLabel::Alakazam);
    let f = &evidence(&out, "net.firewall").facts;
    assert_eq!(f["provider"]["ackMatches"], true);
    assert_eq!(f["nft"]["chains"], json!([]), "the host result is in facts");
    let ev = evidence(&out, "net.firewall");
    assert!(ev.redactions.iter().any(|r| r == "firewall-view:open"), "{:?}", ev.redactions);

    // A stale ack: the host result stands.
    rig.reads.firewall = Some(provider_ack("sha256:2222222222222222222222222222222222222222222222222222222222222222"));
    assert_eq!(fw(&rig), (Status::Gap, "No input firewall found on this server.".to_string()));
    // managedBy owner with a matching hash: not a provider firewall.
    let mut ack = provider_ack(VIEW);
    ack["managedBy"] = json!("owner");
    rig.reads.firewall = Some(ack);
    assert_eq!(fw(&rig).0, Status::Gap);

    // A matching ack on a host whose inet input chain is drop: pass on
    // the host; the ack only in facts.
    rig.reads.firewall = Some(provider_ack(VIEW));
    rig.reads.nft = nft_reply(&[("inet", "filter", "input", "drop")], &[], &[]);
    let out = rig.run();
    let row = rows(&out, FW).into_iter().next().expect("row");
    assert_eq!(row.status, Status::Pass);
    assert!(!row.self_reported);
    assert_eq!(evidence(&out, "net.firewall").facts["provider"]["ackMatches"], true);

    // An unreadable provider record with no host chain: unknown.
    rig.reads.nft = nft_reply(&[], &[], &[]);
    rig.reads.firewall = None;
    assert_eq!(fw(&rig).0, Status::Unknown);
}

/// T-ENC-25: with every agent fenced the provider item still reads
/// unknown, self-reported, "Recorded at the provider; not checked from
/// this server"; never pass. An agent with no live session counts as
/// unfenced.
#[test]
fn firewall_provider_item_never_passes_even_all_fenced() {
    let mut rig = Rig::new();
    rig.mode = OwnerMode::Hosted;
    let db = rig.db();
    rig.project(&db, "ws_sales", "sales", "/srv/agents/sales");
    rig.reads.nft = nft_reply(&[], &[], &[]);
    rig.reads.firewall = Some(provider_ack(VIEW));
    rig.fences = Some(vec![fenced("ws_sales")]);
    let out = rig.run();
    let row = rows(&out, FW).into_iter().next().expect("row");
    assert_eq!(row.status, Status::Unknown, "never pass: {}", row.reason);
    assert!(row.self_reported);
    assert!(row.reason.starts_with("Recorded at the provider; not checked from this server. Ask the provider for its own evidence."), "{}", row.reason);
    assert!(row.reason.contains("Self-reported by the Owner (`alex`,"), "{}", row.reason);
    assert_eq!(evidence(&out, "net.firewall").facts["anyAgentUnfenced"], false);

    // Not running = unfenced for this rule.
    rig.fences = Some(Vec::new());
    let (st, why) = fw(&rig);
    assert_eq!(st, Status::Unknown);
    assert!(why.contains(&format!("recorded by {} Web", crate::brand::PRODUCT_NAME)), "{why}");

    // The rule itself, every fence state: never pass.
    let f = Firewall::new(Arc::new(rig.reads.clone()));
    for unfenced in [true, false] {
        let facts = json!({
            "platform": "linux",
            "nft": {"read": "ok", "chains": [], "legacy": {"ipv4": [], "ipv6": []}},
            "provider": {"readable": true, "managedBy": "k2", "ack": true, "ackMatches": true, "provider": "ovh", "by": "alex", "recordedAtMs": 1, "appliedAtMs": 1},
            "anyAgentUnfenced": unfenced,
        });
        let r = f.evaluate(&facts, &EvalCtx::new(rig.now));
        assert_eq!(r[0].status, Status::Unknown);
        assert!(r[0].self_reported);
    }
}

// ── the root helper client (§4.12, T-ENC-20, T-ENC-21) ───────────────

fn helper_version(protocol: u32, flag: Option<bool>) -> Value {
    let mut v = json!({"name": "k2-root-helper", "protocol": protocol, "namespaces": {"helper": true, "agentscope": true}});
    if let Some(f) = flag {
        v["namespaces"]["compliance"] = json!(f);
    }
    v
}

/// The client calls the op only on a helper at or above the protocol (21)
/// AND with `namespaces.compliance`; a 20 helper is too old even with the
/// flag; the argv is exactly the op; the helper's error words map to fixed
/// failures and are dropped.
#[test]
fn the_helper_client_gates_on_protocol_and_flag() {
    let called = std::cell::Cell::new(0);
    let never = |_: &[String]| -> Result<Vec<u8>, String> {
        called.set(called.get() + 1);
        Ok(b"{}".to_vec())
    };
    assert_eq!(nft_input_policy_via_helper(None, never), NftRead::NoHelper);
    assert_eq!(nft_input_policy_via_helper(Some(&helper_version(19, Some(true))), never), NftRead::HelperTooOld);
    assert_eq!(nft_input_policy_via_helper(Some(&helper_version(20, Some(true))), never), NftRead::HelperTooOld, "20 is below the op's 21, whatever the flag says");
    assert_eq!(nft_input_policy_via_helper(Some(&helper_version(20, None)), never), NftRead::HelperTooOld);
    assert_eq!(nft_input_policy_via_helper(Some(&helper_version(21, None)), never), NftRead::HelperTooOld, "never the number alone");
    assert_eq!(nft_input_policy_via_helper(Some(&helper_version(21, Some(false))), never), NftRead::HelperTooOld, "never the number alone");
    assert_eq!(called.get(), 0, "T-ENC-21: an older helper is never called");
    assert!(!os_reads::helper_has_nft_input_policy(&helper_version(20, Some(true))));
    assert!(os_reads::helper_has_nft_input_policy(&helper_version(21, Some(true))));
    assert!(os_reads::helper_has_nft_input_policy(&helper_version(22, Some(true))), "additive: a newer helper keeps it");

    let seen = std::cell::RefCell::new(Vec::new());
    let read = nft_input_policy_via_helper(Some(&helper_version(21, Some(true))), |argv: &[String]| {
        seen.borrow_mut().push(argv.to_vec());
        Ok(br#"{"chains": [], "legacy": {"ipv4": [], "ipv6": []}, "bytes": 2}"#.to_vec())
    });
    assert!(matches!(read, NftRead::Reply(_)));
    assert_eq!(seen.into_inner(), vec![vec!["compliance".to_string(), "nft-input-policy".to_string()]]);

    let canary = "ghp_helpererrorcanary000000000000000000";
    let v = helper_version(21, Some(true));
    for (text, want) in [
        (format!("root helper compliance nft-input-policy: exit 5: nft-input-policy: truncated (nft output over 64 KiB) {canary}"), NftRead::Failed(NftFailure::Truncated)),
        (format!("exit 5: nft-input-policy: timed out (nft killed) {canary}"), NftRead::Failed(NftFailure::Timeout)),
        (format!("exit 3: nft-input-policy: nft not installed {canary}"), NftRead::Failed(NftFailure::NftMissing)),
        (format!("exit 5: nft-input-policy: nft failed {canary}"), NftRead::Failed(NftFailure::NftFailed)),
        (format!("root helper refused `compliance nft-input-policy`: caller_not_daemon {canary}"), NftRead::Failed(NftFailure::NotDaemon)),
        (format!("root helper refused `x` (unknown to it) {canary}"), NftRead::HelperTooOld),
        (canary.to_string(), NftRead::Failed(NftFailure::Other)),
    ] {
        let got = nft_input_policy_via_helper(Some(&v), |_: &[String]| Err(text.clone()));
        assert_eq!(got, want, "{text}");
    }
    assert_eq!(nft_input_policy_via_helper(Some(&v), |_: &[String]| Ok(b"not json".to_vec())), NftRead::Failed(NftFailure::Unreadable));
    assert_eq!(nft_input_policy_via_helper(Some(&v), |_: &[String]| Ok(b"[1]".to_vec())), NftRead::Failed(NftFailure::Unreadable));
}

/// k2-core doesn't link the protocol crate; its copies must equal it, and
/// the argv must be the catalog's daemon-class op.
#[test]
fn the_client_constants_match_the_protocol_crate() {
    use k2_root_proto::verbs::{Class, Verb};
    assert_eq!(os_reads::COMPLIANCE_MIN_PROTOCOL, k2_root_proto::version::COMPLIANCE_MIN_PROTOCOL);
    assert!(k2_root_proto::version::PROTOCOL >= os_reads::COMPLIANCE_MIN_PROTOCOL);
    assert_eq!(os_reads::NFT_MAX_BYTES, k2_root_proto::compliance::NFT_MAX_BYTES);
    let v = Verb::parse(os_reads::NFT_INPUT_POLICY_ARGV).expect("in the catalog");
    assert_eq!(v, Verb::ComplianceNftInputPolicy);
    assert_eq!(v.class(), Class::Daemon);
    assert!(!v.takes_lock());
    assert_eq!(encryption_host::K2_NFT_TABLE, k2_root_proto::apps::NFT_TABLE);
}

/// The reply's extra fields are dropped and listed (R-8, R-10); odd names
/// are not kept.
#[test]
fn the_nft_reply_goes_through_its_allow_list() {
    let canary = "ghp_nftreplycanary00000000000000000000000";
    let mut rig = Rig::new();
    rig.reads.nft = NftRead::Reply(json!({
        "chains": [
            {"family": "inet", "table": "filter", "chain": "input", "hook": "input", "policy": "drop", "rules": [canary]},
            {"family": "ip6", "table": format!("t {canary}"), "chain": "input", "hook": "input", "policy": "drop"},
        ],
        "legacy": {"ipv4": [canary, "filter"], "ipv6": []},
        "sets": [{"elem": [canary]}],
        "bytes": 12,
    }));
    let out = rig.run();
    let ev = evidence(&out, "net.firewall");
    let shown = format!("{}{}", ev.facts, out.results.iter().map(|r| r.reason.clone()).collect::<String>());
    assert!(!shown.contains(canary), "{shown}");
    for want in ["nft-input-policy:chains[].rules", "nft-input-policy:sets"] {
        assert!(ev.redactions.iter().any(|r| r == want), "{want} not in {:?}", ev.redactions);
    }
    assert_eq!(head(&out, FW).0, Status::Pass);
}

// ── the in-daemon command runner ─────────────────────────────────────

/// The runner: stdout capped (and the child killed), a timeout kills,
/// stderr is never read, `LC_ALL=C` is set, a missing program is
/// `source_missing`.
#[test]
fn the_in_daemon_runner_caps_times_out_and_drops_stderr() {
    let cmd = |args: &'static [&'static str], timeout: Duration, max: usize| OsCommand {
        program: "/bin/sh",
        args,
        env: os_reads::OS_ENV,
        timeout,
        max_bytes: max,
    };
    let started = Instant::now();
    let out = os_command_in_daemon(&cmd(&["-c", "exec yes 0123456789"], Duration::from_secs(10), 4096)).expect("runs");
    assert!(out.truncated && out.stdout.len() == 4096 && out.exit_code.is_none(), "{} {:?}", out.stdout.len(), out.exit_code);
    assert!(started.elapsed() < Duration::from_secs(5));

    let started = Instant::now();
    let out = os_command_in_daemon(&cmd(&["-c", "exec sleep 30"], Duration::from_millis(300), 4096)).expect("runs");
    assert!(out.timed_out && out.exit_code.is_none());
    assert!(started.elapsed() < Duration::from_secs(5));

    let out = os_command_in_daemon(&cmd(&["-c", "yes ghp_stderrcanary | head -c 300000 >&2; printf '%s' \"$LC_ALL\""], Duration::from_secs(10), 4096)).expect("runs");
    assert_eq!((out.exit_code, out.stdout.as_str()), (Some(0), "C"));
    assert!(!out.stdout.contains("ghp_"), "stderr never read");

    let missing = OsCommand { program: "/nonexistent/k2-test-no-such-tool", ..cmd(&[], Duration::from_secs(1), 16) };
    let err = os_command_in_daemon(&missing).expect_err("missing");
    assert_eq!(err.code, crate::compliance::ErrorCode::SourceMissing);
}

/// The runner's child reads a closed stdin (end of file at once) and runs
/// in `/`; stopped at the timeout or at the cap, it is gone, not left
/// running. Unix only: it checks the stopped child's process id.
#[cfg(unix)]
#[test]
fn the_in_daemon_runner_closes_stdin_runs_in_root_and_leaves_no_child() {
    let cmd = |args: &'static [&'static str], timeout: Duration, max: usize| OsCommand {
        program: "/bin/sh",
        args,
        env: os_reads::OS_ENV,
        timeout,
        max_bytes: max,
    };
    let out = os_command_in_daemon(&cmd(&["-c", "if read -r _; then echo got; else echo eof; fi; pwd"], Duration::from_secs(5), 4096)).expect("runs");
    assert_eq!((out.exit_code, out.stdout.as_str()), (Some(0), "eof\n/\n"), "stdin closed, run in /");

    for (script, timeout, what) in [
        ("echo $$ > \"$0\"; exec sleep 30", Duration::from_secs(2), "the timeout"),
        ("echo $$ > \"$0\"; exec yes 0123456789", Duration::from_secs(10), "the cap"),
    ] {
        let pid_file = std::env::temp_dir().join(format!("k2-os-run-{}-{}", std::process::id(), uuid::Uuid::new_v4().simple()));
        let path: &'static str = Box::leak(pid_file.to_string_lossy().into_owned().into_boxed_str());
        let args: &'static [&'static str] = Box::leak(vec!["-c", script, path].into_boxed_slice());
        let out = os_command_in_daemon(&cmd(args, timeout, 4096)).expect("runs");
        assert!(out.exit_code.is_none() && (out.timed_out || out.truncated), "{what}: {:?} {}", out.exit_code, out.stdout.len());
        let pid: i32 = std::fs::read_to_string(&pid_file).expect("pid file").trim().parse().expect("pid");
        std::fs::remove_file(&pid_file).expect("remove pid file");
        // SAFETY: signal 0 sends nothing; it only asks whether `pid` exists.
        let alive = unsafe { libc::kill(pid, 0) } == 0;
        assert!(!alive, "{what}: the child {pid} is still running");
    }
}

/// The collectors themselves, alone (registered by `r0_collectors` with
/// the pack's ids).
#[test]
fn the_b11_collectors_are_registered() {
    let rig = Rig::new();
    let ids: Vec<&str> = rig.collectors().iter().map(|c| c.id()).collect();
    for id in ["patch.os", "host.disk_encryption", "net.firewall"] {
        assert!(ids.contains(&id), "{id} not registered");
    }
    assert_eq!(OsUpdates::new(Arc::new(rig.reads.clone())).checks()[0].id, OS_UPDATES.id);
    assert_eq!(DiskEncryption::new(Arc::new(rig.reads.clone())).checks()[0].id, DISK.id);
    assert_eq!(FIREWALL.criteria, &["CC6.6"]);
    assert_eq!(DISK.criteria, &["C1.1"]);
    assert_eq!(OS_UPDATES.criteria, &["CC7.1"]);
}
