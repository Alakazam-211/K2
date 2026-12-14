//! CLI packer, header-padding checker, and verifier for standalone macOS
//! daemon `__K2EMBED,__payload` helper embedding.
//!
//! Usage:
//!   k2-embed-pack check-header --daemon <in>
//!   k2-embed-pack pack --daemon <in> --ptyd <ptyd> --export <export> --out <out>
//!   k2-embed-pack verify --daemon <in> [--ptyd <ptyd>] [--export <export>] [--require-codesign]
//!   k2-embed-pack dump-embedded
//!
//! Exit codes:
//!   0  success
//!   1  error (invalid Mach-O, unknown load command, unsigned/wrong-arch helper, I/O error, etc.)
//!   2  missing subcommand
//!   65 insufficient Mach-O header padding (`check-header` and `pack` only)

use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use k2_embed::macho::{
    check_header_pad, inject_k2embed, verify_packed_daemon, MachoError,
    EXIT_INSUFFICIENT_HEADER_PAD,
};

enum CliError {
    InsufficientHeaderPad(String),
    Other(String),
}

impl From<String> for CliError {
    fn from(msg: String) -> Self {
        Self::Other(msg)
    }
}

fn usage() -> &'static str {
    "usage:\n  k2-embed-pack check-header --daemon <in>\n  k2-embed-pack pack --daemon <in> --ptyd <ptyd> --export <export> --out <out>\n  k2-embed-pack verify --daemon <in> [--ptyd <ptyd>] [--export <export>] [--require-codesign]\n  k2-embed-pack dump-embedded\n\nexit codes:\n  0   ok\n  1   error\n  65  insufficient Mach-O header padding (check-header and pack)"
}

fn next_path(args: &mut impl Iterator<Item = OsString>, flag: &str) -> Result<PathBuf, String> {
    args.next().map(PathBuf::from).ok_or_else(|| format!("missing value for {flag}"))
}

fn write_atomic(out: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = out.parent().unwrap_or_else(|| Path::new("."));
    let file_name = out
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("k2-daemon");
    let tmp = parent.join(format!(".{file_name}.{}.tmp", std::process::id()));
    {
        let mut f = fs::File::create(&tmp).map_err(|e| format!("create {}: {e}", tmp.display()))?;
        f.write_all(bytes).map_err(|e| format!("write {}: {e}", tmp.display()))?;
        f.sync_all().map_err(|e| format!("sync {}: {e}", tmp.display()))?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("chmod {}: {e}", tmp.display()))?;
    }
    fs::rename(&tmp, out).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("rename {} -> {}: {e}", tmp.display(), out.display())
    })
}

fn run_check_header(mut args: impl Iterator<Item = OsString>) -> Result<(), CliError> {
    let mut daemon: Option<PathBuf> = None;

    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--daemon") => daemon = Some(next_path(&mut args, "--daemon")?),
            other => return Err(CliError::Other(format!("unexpected argument: {:?}\n{}", other, usage()))),
        }
    }

    let daemon = daemon.ok_or_else(|| CliError::Other(format!("missing --daemon\n{}", usage())))?;
    let daemon_bytes = fs::read(&daemon).map_err(|e| format!("read {}: {e}", daemon.display()))?;
    let report = check_header_pad(&daemon_bytes).map_err(|e| {
        let msg = format!("check-header {} failed: {e}", daemon.display());
        match e {
            MachoError::InsufficientHeaderPadding { .. } => CliError::InsufficientHeaderPad(msg),
            _ => CliError::Other(msg),
        }
    })?;

    println!(
        "k2-embed-pack: header-pad ok {} (available={}B needed={}B slack={}B)",
        daemon.display(),
        report.available,
        report.needed,
        report.slack,
    );
    Ok(())
}

fn run_pack(mut args: impl Iterator<Item = OsString>) -> Result<(), CliError> {
    let mut daemon: Option<PathBuf> = None;
    let mut ptyd: Option<PathBuf> = None;
    let mut export: Option<PathBuf> = None;
    let mut out: Option<PathBuf> = None;

    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--daemon") => daemon = Some(next_path(&mut args, "--daemon")?),
            Some("--ptyd") => ptyd = Some(next_path(&mut args, "--ptyd")?),
            Some("--export") => export = Some(next_path(&mut args, "--export")?),
            Some("--out") => out = Some(next_path(&mut args, "--out")?),
            other => return Err(CliError::Other(format!("unexpected argument: {:?}\n{}", other, usage()))),
        }
    }

    let daemon = daemon.ok_or_else(|| CliError::Other(format!("missing --daemon\n{}", usage())))?;
    let ptyd = ptyd.ok_or_else(|| CliError::Other(format!("missing --ptyd\n{}", usage())))?;
    let export = export.ok_or_else(|| CliError::Other(format!("missing --export\n{}", usage())))?;
    let out = out.ok_or_else(|| CliError::Other(format!("missing --out\n{}", usage())))?;

    let daemon_bytes = fs::read(&daemon).map_err(|e| format!("read {}: {e}", daemon.display()))?;
    let ptyd_bytes = fs::read(&ptyd).map_err(|e| format!("read {}: {e}", ptyd.display()))?;
    let export_bytes = fs::read(&export).map_err(|e| format!("read {}: {e}", export.display()))?;

    let (packed, report) = inject_k2embed(&daemon_bytes, &ptyd_bytes, &export_bytes).map_err(|e| {
        let msg = format!("inject __K2EMBED failed: {e}");
        match e {
            MachoError::InsufficientHeaderPadding { .. } => CliError::InsufficientHeaderPad(msg),
            _ => CliError::Other(msg),
        }
    })?;
    write_atomic(&out, &packed)?;

    println!(
        "k2-embed-pack: packed {} -> {} (cpu={:#x}, __K2EMBED fileoff={:#x} vmaddr={:#x} filesize={} payload={}, linkedit_delta=+{:#x}, relocated_cmds={}, stripped_sig={})",
        daemon.display(),
        out.display(),
        report.cpu_type,
        report.embed_fileoff,
        report.embed_vmaddr,
        report.embed_filesize,
        report.payload_len,
        report.linkedit_delta,
        report.relocated_commands,
        report.stripped_code_signature,
    );
    Ok(())
}

fn run_verify(mut args: impl Iterator<Item = OsString>) -> Result<(), String> {
    let mut daemon: Option<PathBuf> = None;
    let mut ptyd: Option<PathBuf> = None;
    let mut export: Option<PathBuf> = None;
    let mut require_codesign = false;

    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--daemon") => daemon = Some(next_path(&mut args, "--daemon")?),
            Some("--ptyd") => ptyd = Some(next_path(&mut args, "--ptyd")?),
            Some("--export") => export = Some(next_path(&mut args, "--export")?),
            Some("--require-codesign") => require_codesign = true,
            other => return Err(format!("unexpected argument: {:?}\n{}", other, usage())),
        }
    }

    let daemon = daemon.ok_or_else(|| format!("missing --daemon\n{}", usage()))?;
    let daemon_bytes = fs::read(&daemon).map_err(|e| format!("read {}: {e}", daemon.display()))?;
    let expected_ptyd = match ptyd {
        Some(p) => Some(fs::read(&p).map_err(|e| format!("read {}: {e}", p.display()))?),
        None => None,
    };
    let expected_export = match export {
        Some(p) => Some(fs::read(&p).map_err(|e| format!("read {}: {e}", p.display()))?),
        None => None,
    };

    let bundle = verify_packed_daemon(
        &daemon_bytes,
        expected_ptyd.as_deref(),
        expected_export.as_deref(),
        require_codesign,
    )
    .map_err(|e| format!("verify {} failed: {e}", daemon.display()))?;

    println!(
        "k2-embed-pack: verified {} (ptyd={}B sha256={}..., export={}B sha256={}...)",
        daemon.display(),
        bundle.ptyd.bytes.len(),
        &bundle.ptyd.sha256_hex[..12],
        bundle.export.bytes.len(),
        &bundle.export.sha256_hex[..12],
    );
    Ok(())
}

fn run_dump_embedded(mut args: impl Iterator<Item = OsString>) -> Result<(), String> {
    if let Some(arg) = args.next() {
        return Err(format!("unexpected argument: {:?}\n{}", arg, usage()));
    }
    match k2_embed::reader::current_process_bundle()? {
        None => Err("no __K2EMBED,__payload section mapped in current process".to_string()),
        Some(bundle) => {
            println!("ptyd_len={}", bundle.ptyd.bytes.len());
            println!("ptyd_sha256={}", bundle.ptyd.sha256_hex);
            println!("export_len={}", bundle.export.bytes.len());
            println!("export_sha256={}", bundle.export.sha256_hex);
            Ok(())
        }
    }
}

fn main() -> ExitCode {
    let mut args = std::env::args_os();
    let _prog = args.next();
    let Some(sub) = args.next() else {
        eprintln!("{}", usage());
        return ExitCode::from(2);
    };
    let res = match sub.to_str() {
        Some("check-header") => run_check_header(args),
        Some("pack") => run_pack(args),
        Some("verify") => run_verify(args).map_err(CliError::Other),
        Some("dump-embedded") => run_dump_embedded(args).map_err(CliError::Other),
        Some("-h") | Some("--help") => {
            println!("{}", usage());
            return ExitCode::SUCCESS;
        }
        _ => Err(CliError::Other(format!("unknown subcommand {:?}\n{}", sub, usage()))),
    };
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(CliError::InsufficientHeaderPad(msg)) => {
            eprintln!("k2-embed-pack: error: {msg}");
            ExitCode::from(EXIT_INSUFFICIENT_HEADER_PAD as u8)
        }
        Err(CliError::Other(msg)) => {
            eprintln!("k2-embed-pack: error: {msg}");
            ExitCode::FAILURE
        }
    }
}
