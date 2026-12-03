//! The release Mac's takeover rehearsal, first pass (`--dry-run`): build
//! the real plan for this account (the user record's home, K2's install,
//! the K5.app given) and run every preflight check with nothing written,
//! made or changed. Prints what a real run would act on and the steps, or
//! the refusal a real run would answer first. Exit 0: it would start; 3: a
//! refusal; 2: usage.
//!
//! Build with brand k5 (`K2_BRAND_DIR=brand/k5`); any other brand has no
//! takeover. See `scripts/rigs/k5-takeover/rehearse-mac.sh`.

#[cfg(all(unix, k2_bridge_receive))]
fn main() {
    use std::path::PathBuf;
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 3 || args[1] != "--dry-run" {
        eprintln!("usage: takeover_dry_run --dry-run /Applications/K5.app");
        std::process::exit(2);
    }
    let app = PathBuf::from(&args[2]);
    let daemon = k2_client::daemon_lifecycle::nested_daemon_path(&app.join("Contents"));
    let cli = app.join("Contents").join("Resources").join("cli").join(k2_client::brand::CLI_NAME);
    let Some(home) = k2_client::k5_bridge::real_home::real_user_home() else {
        eprintln!("no user record for this account");
        std::process::exit(3);
    };
    let names = k2_client::takeover::entry::own_cli_names();
    let own = k2_client::takeover::entry::own_ids(&names, env!("CARGO_PKG_VERSION"));
    let Some(plan) = k2_client::takeover::plan::Plan::for_this_mac(&home, &app, &daemon, &cli, &own) else {
        eprintln!("K5's journal folder can't be named");
        std::process::exit(3);
    };
    let os = k2_client::takeover::real_os::RealOs::new();
    let t = k2_client::takeover::Takeover::new(plan, &os, Vec::new());
    match t.dry_run() {
        Ok(lines) => {
            println!("DRY RUN: the takeover would start (nothing was changed)");
            for l in lines {
                println!("  {l}");
            }
            println!("  note: a real Mac run also needs the receiver's two steps (C6): {:?}", k2_client::takeover::entry::MAC_REQUIRED_HOOKS);
        }
        Err(o) => {
            println!("DRY RUN: a real run would answer {o:?} (nothing was changed)");
            std::process::exit(3);
        }
    }
}

#[cfg(not(all(unix, k2_bridge_receive)))]
fn main() {
    eprintln!("this build has no takeover: build it with K2_BRAND_DIR=brand/k5");
    std::process::exit(2);
}
