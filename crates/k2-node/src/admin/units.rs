//! Service files for the root executor (prd-k2-node-admin-v1 §5, §5.2):
//! a systemd socket + service on Linux, a LaunchDaemon with a launchd
//! socket on macOS. Rendered here so they're golden-tested.
use k2_brand::PRODUCT_NAME;

pub struct AdminUnitParams<'a> {
    pub binary: &'a str,
    pub home: &'a str,
    pub config: &'a str,
    pub state: &'a str,
    pub socket: &'a str,
    /// Linux: group name; macOS: numeric gid as a string.
    pub group: &'a str,
    /// A pool host's `[microvm] data_dir` (Linux): the executor waits for
    /// its mount at boot (`Wants=` + `After=` the mount unit) but starts
    /// without it, so the box stays reachable for remote repair (the
    /// Steward, m_Thtmo1WcKw). Without the quota'd XFS there, Ready
    /// refuses every VM and Release and recovery touch nothing under it.
    pub vm_data_dir: Option<&'a str>,
}

/// The mount unit for path `d` (as `systemd-escape --path --suffix=mount`
/// for the paths [`check_vm_data_dir`] allows): `/srv/k2-vm` is
/// `srv-k2\x2dvm.mount`.
pub fn mount_unit(d: &str) -> String {
    let mut out = String::new();
    for (i, b) in d.trim_matches('/').bytes().enumerate() {
        match b {
            b'/' => out.push('-'),
            b'.' if i == 0 => out.push_str("\\x2e"),
            b'-' => out.push_str("\\x2d"),
            b => out.push(b as char),
        }
    }
    out + ".mount"
}

/// A `--vm-data-dir` the unit can carry as is: absolute, no `..`, only
/// `A-Z a-z 0-9 / . _ -` (as `[microvm] data_dir`).
pub fn check_vm_data_dir(d: &str) -> Result<(), String> {
    let parts: Vec<&str> = d.strip_prefix('/').map(|r| r.split('/').collect()).unwrap_or_default();
    if parts.is_empty()
        || parts.iter().any(|c| c.is_empty() || *c == "." || *c == "..")
        || !d.bytes().all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(&b))
    {
        return Err(format!(
            "--vm-data-dir {d:?}: an absolute path of A-Z a-z 0-9 / . _ - (not /, no . or .. or empty parts)"
        ));
    }
    Ok(())
}

pub const LINUX_SOCKET_UNIT: &str = "k2-node-admin.socket";
pub const LINUX_SERVICE_UNIT: &str = "k2-node-admin.service";
pub const MACOS_LABEL: &str = "dev.k2.node-admin";

pub fn render_socket_unit(p: &AdminUnitParams<'_>) -> String {
    format!(
        "# {PRODUCT_NAME} node admin: the root executor's local socket (no network door).\n\
[Unit]\n\
Description=K2 node admin executor socket\n\
\n\
[Socket]\n\
ListenStream={socket}\n\
SocketMode=0660\n\
SocketUser=root\n\
SocketGroup={group}\n\
Accept=no\n\
\n\
[Install]\n\
WantedBy=sockets.target\n",
        socket = p.socket,
        group = p.group,
    )
}

pub fn render_service_unit(p: &AdminUnitParams<'_>) -> String {
    format!(
        "# {PRODUCT_NAME} node admin: the root executor. It runs only commands signed by the\n\
# pinned controller (and, for privileged ones, the owner's approval key),\n\
# checked here, as root. prd-k2-node-admin-v1.\n\
[Unit]\n\
Description=K2 node admin executor (checks signed commands itself)\n\
Requires={sock}\n\
After={sock}\n\
{mounts}\
\n\
[Service]\n\
Type=simple\n\
ExecStart={binary} admin serve --config-dir {config} --state-dir {state} --home {home} --binary {binary}\n\
Restart=on-failure\n\
RestartSec=2\n\
# The executor's systemd-run --wait helpers (one per walled job) outlive it:\n\
# an exit to re-exec after an update, or a crash, never takes them (or the\n\
# jobs they hold) with it. prd-compute-update-continuity-v1 C5.\n\
KillMode=process\n\
UMask=0077\n\
WorkingDirectory=/\n\
\n\
[Install]\n\
Also={sock}\n",
        sock = LINUX_SOCKET_UNIT,
        mounts = p
            .vm_data_dir
            .map(|d| {
                let m = mount_unit(d);
                format!(
                    "# The microVM pool's data volume (quota'd XFS): waited for, not required, so the\n\
                     # executor stays reachable without it (Ready then refuses every VM).\nWants={m}\nAfter={m}\n"
                )
            })
            .unwrap_or_default(),
        binary = p.binary,
        config = p.config,
        state = p.state,
        home = p.home,
    )
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// `/Library/LaunchDaemons/dev.k2.node-admin.plist`. Socket-activated:
/// launchd owns the socket (0660 = 432, root, the node group) and starts
/// the executor on demand.
pub fn render_plist(p: &AdminUnitParams<'_>) -> String {
    let args = [
        p.binary,
        "admin",
        "serve",
        "--config-dir",
        p.config,
        "--state-dir",
        p.state,
        "--home",
        p.home,
        "--binary",
        p.binary,
    ];
    let mut argv = String::new();
    for a in args {
        argv.push_str(&format!("\t\t<string>{}</string>\n", xml(a)));
    }
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<!-- {PRODUCT_NAME} node admin executor (root). Runs only signed commands it checks itself. -->
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{label}</string>
	<key>ProgramArguments</key>
	<array>
{argv}	</array>
	<key>UserName</key>
	<string>root</string>
	<key>Sockets</key>
	<dict>
		<key>Listener</key>
		<dict>
			<key>SockPathName</key>
			<string>{socket}</string>
			<key>SockPathMode</key>
			<integer>432</integer>
			<key>SockPathOwner</key>
			<integer>0</integer>
			<key>SockPathGroup</key>
			<integer>{group}</integer>
		</dict>
	</dict>
	<key>Umask</key>
	<integer>63</integer>
	<key>WorkingDirectory</key>
	<string>/</string>
	<key>StandardErrorPath</key>
	<string>/Library/Logs/k2-node-admin.log</string>
</dict>
</plist>
"#,
        label = MACOS_LABEL,
        argv = argv,
        socket = xml(p.socket),
        group = xml(p.group),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `tests/golden/<name>`, brand k2's words; another brand's copy, where
    /// its words differ, is `tests/golden/<brand id>/<name>` (brand k5:
    /// the product's name in the comments and descriptions).
    fn golden(name: &str) -> String {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
        let brand = dir.join(k2_brand::BRAND_ID).join(name);
        let p = if k2_brand::BRAND_ID != "k2" && brand.exists() { brand } else { dir.join(name) };
        std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("read golden {}: {e}", p.display()))
    }

    #[test]
    fn units_match_goldens() {
        let l = AdminUnitParams {
            binary: "/usr/local/libexec/k2-node",
            home: "/var/lib/k2node",
            config: "/etc/k2-node",
            state: "/var/lib/k2-node-admin",
            socket: "/run/k2-node-admin.sock",
            group: "k2node",
            vm_data_dir: None,
        };
        assert_eq!(render_socket_unit(&l), golden("linux-k2-node-admin.socket"));
        assert_eq!(render_service_unit(&l), golden("linux-k2-node-admin.service"));
        assert!(!render_service_unit(&l).contains(".mount"), "only a pool host's");
        // A microVM pool host: the executor waits for, and needs, its data volume.
        let pool = AdminUnitParams {
            vm_data_dir: Some("/srv/jailer"),
            ..l
        };
        assert_eq!(render_service_unit(&pool), golden("linux-k2-node-admin-vm.service"));
        assert_eq!(render_service_unit(&pool).matches("Requires=").count(), 1, "the socket's only, never the mount");
        assert_eq!(mount_unit("/srv/jailer"), "srv-jailer.mount");
        // systemd-escape --path --suffix=mount (a pool host, 12-04), kept as is by a unit file.
        assert_eq!(mount_unit("/srv/k2-vm"), "srv-k2\\x2dvm.mount");
        assert_eq!(mount_unit("/srv/k2_vm/data.1"), "srv-k2_vm-data.1.mount");
        check_vm_data_dir("/srv/jailer").unwrap();
        for bad in [
            "srv/jailer",
            "/",
            "/srv/../etc",
            "/srv//x",
            "/srv/./x",
            "/srv/x/",
            "/srv/a b",
            "/srv/x\nExecStartPre=/bin/sh",
        ] {
            assert!(check_vm_data_dir(bad).is_err(), "{bad:?}");
        }
        let m = AdminUnitParams {
            binary: "/Library/Application Support/K2/node/k2-node",
            home: "/var/k2node",
            config: "/etc/k2-node",
            state: "/var/db/k2-node-admin",
            socket: "/var/run/k2-node-admin.sock",
            group: "399",
            vm_data_dir: None,
        };
        assert_eq!(render_plist(&m), golden("macos-dev.k2.node-admin.plist"));
        assert!(!render_service_unit(&l).contains("User="), "the executor is root by design; jobs never are");
        // C5: unconditional, so the 0.46.4 manual install carries it (units
        // are written only by installers; it can't arrive by a remote update).
        assert_eq!(render_service_unit(&l).lines().filter(|x| *x == "KillMode=process").count(), 1);
    }
}
