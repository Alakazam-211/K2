//! `kessel-ptyd`: the PTY host binary. See [`kessel_pty::cli`] for its
//! modes; `kessel-ptyd --help` lists them.

#[cfg(unix)]
fn main() {
    std::process::exit(kessel_pty::cli::main(&kessel_pty::Names::KESSEL));
}

#[cfg(not(unix))]
fn main() {
    eprintln!("kessel-ptyd: macOS and Linux only for now");
    std::process::exit(1);
}
