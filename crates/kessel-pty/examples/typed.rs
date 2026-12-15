//! The typed client in one page: launch a private host, run a program on a
//! PTY, type into it, read its output to its exit, and leave nothing
//! behind.
//!
//! ```text
//! cargo build -p kessel-pty --bins
//! cargo run -p kessel-pty --example typed                    # finds target/<profile>/kessel-ptyd
//! cargo run -p kessel-pty --example typed -- /path/to/kessel-ptyd
//! ```

#[cfg(unix)]
fn main() {
    std::process::exit(match run() {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("typed: {e}");
            1
        }
    });
}

#[cfg(unix)]
fn run() -> Result<(), Box<dyn std::error::Error>> {
    use kessel_pty::host::{Event, Host, HostConfig, SessionId, SpawnSpec};
    use std::path::PathBuf;

    let helper: PathBuf = match std::env::args().nth(1) {
        Some(p) => p.into(),
        // `target/<profile>/examples/typed` → `target/<profile>/kessel-ptyd`.
        None => std::env::current_exe()?.parent().and_then(|d| d.parent()).ok_or("no host path")?.join("kessel-ptyd"),
    };
    let helper = std::fs::canonicalize(helper)?;
    // A private state home of our own (the host makes its run directory 0700).
    let home = std::env::temp_dir().join(format!("kpty-typed-{}", std::process::id()));
    std::fs::create_dir_all(&home)?;

    let result = (|| -> Result<(), Box<dyn std::error::Error>> {
        let host = Host::connect_or_launch(&HostConfig::new(kessel_pty::Names::KESSEL, &helper, &home))?;
        println!("host {} (boot {})", host.version(), host.boot_id());

        let mut spec = SpawnSpec::new(["/bin/sh", "-c", "read name; echo \"hello, $name\"; exit 3"]);
        spec.env = vec![("PATH".into(), "/usr/bin:/bin".into())];
        let key = host.spawn(&SessionId::random()?, &spec)?;
        println!("spawned pid {} as {key}", key.pid());

        let mut stream = host.attach(&key, 0)?;
        stream.input()?.send(b"kessel\n")?;
        let mut output = Vec::new();
        while let Some(event) = stream.next_event()? {
            match event {
                Event::Gap { wanted, first } => println!("gap: {} bytes lost", first - wanted),
                Event::Output { bytes, .. } => output.extend_from_slice(&bytes),
                Event::Live { next } => println!("live from offset {next}"),
                Event::Exited { status, end } => {
                    println!("exited {status:?} after {end} bytes");
                    host.ack_exit(&key)?;
                }
                Event::Detached { next } => return Err(format!("detached at {next} while the child ran").into()),
            }
        }
        let text = String::from_utf8_lossy(&output);
        print!("{text}");
        if !text.contains("hello, kessel") {
            return Err("the program's answer never arrived".into());
        }
        host.shutdown(false)?;
        Ok(())
    })();
    std::fs::remove_dir_all(&home)?;
    result
}

#[cfg(not(unix))]
fn main() {
    eprintln!("the host runs on macOS and Linux only");
}
