//! vault-ssh-passport: the managed ssh config, on a scratch `~/.ssh`
//! (never the real one).

use k2_vault::ssh_agent::{testkeys, AgentKey};

use super::*;

fn blob() -> Vec<u8> {
    AgentKey::parse(testkeys::ed25519().as_bytes()).expect("key").public_blob()
}

fn scratch() -> PathBuf {
    let p = std::env::temp_dir().join(format!("k2-sshconf-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&p).expect("scratch");
    p
}

const SERVER: Facts = Facts { linux: true, display_manager: false, display_env: false };
const DESKTOP: Facts = Facts { linux: true, display_manager: true, display_env: false };
const MAC: Facts = Facts { linux: false, display_manager: false, display_env: true };

#[test]
fn automatic_on_an_agents_server_opt_in_on_a_persons_computer() {
    assert_eq!(decide(Mode::Auto, SERVER).0, Some(Reach::Everything));
    assert_eq!(decide(Mode::Auto, DESKTOP).0, None, "never silent on a person's computer");
    assert_eq!(decide(Mode::Auto, MAC).0, None);
    assert_eq!(decide(Mode::Auto, Facts { display_env: true, ..SERVER }).0, None, "a display: a person's");
    assert_eq!(decide(Mode::On, MAC).0, Some(Reach::K2Sessions), "opted in: K2's sessions only");
    assert_eq!(decide(Mode::On, SERVER).0, Some(Reach::Everything));
    assert_eq!(decide(Mode::Off, SERVER).0, None);
    for m in ["auto", "on", "off"] {
        assert_eq!(Mode::parse(m).map(Mode::as_str), Some(m));
    }
    assert_eq!(Mode::parse("yes"), None);
}

#[test]
fn the_include_goes_first_once_and_comes_out_exactly() {
    let mine = "Host box\n  User ubuntu\n";
    let with = with_include(mine).expect("added");
    assert!(with.starts_with("# Added by"), "{with}");
    assert!(with.ends_with(mine));
    assert_eq!(with_include(&with), None, "added once");
    assert_eq!(without_include(&with), mine, "taken out exactly");
}

#[test]
fn apply_writes_stubs_and_the_block_and_off_puts_everything_back() {
    let ssh = scratch();
    let original = "Host cpanel\n  IdentityFile ~/.ssh/cpanel\n";
    std::fs::write(ssh.join("config"), original).expect("config");
    let sock = PathBuf::from("/run/k2/k2-ssh-abcd1234/agent.sock");
    let (k1, k2) = (blob(), blob());
    let a = apply(&ssh, Some(&sock), &[k1.clone(), k2.clone()], Some(Reach::Everything));
    assert!(a.on && a.included && a.problem.is_none(), "{a:?}");
    assert_eq!(a.keys, 2);
    let conf = std::fs::read_to_string(ssh.join("config.d").join(conf_name())).expect("conf");
    assert!(conf.contains("Host *\n"), "{conf}");
    assert!(conf.contains(&format!("IdentityAgent \"{}\"", sock.display())));
    assert!(conf.contains("IdentitiesOnly yes"));
    for k in [&k1, &k2] {
        let stub = ssh.join(stub_dir_name()).join(stub_name(k));
        assert!(conf.contains(&format!("IdentityFile \"{}\"", stub.display())), "{conf}");
        let pubtext = std::fs::read_to_string(stub.with_extension("pub")).expect("pub stub");
        assert!(pubtext.starts_with("ssh-ed25519 AAAA"), "{pubtext}");
        assert!(!stub.exists(), "no private file is ever there");
    }
    let config = std::fs::read_to_string(ssh.join("config")).expect("config");
    assert!(config.ends_with(original) && config.contains(&format!("Include config.d/{}", conf_name())));
    // Again: nothing changes.
    let before = std::fs::read_to_string(ssh.join("config.d").join(conf_name())).expect("conf");
    apply(&ssh, Some(&sock), &[k1.clone(), k2.clone()], Some(Reach::Everything));
    assert_eq!(std::fs::read_to_string(ssh.join("config.d").join(conf_name())).expect("conf"), before);
    assert_eq!(std::fs::read_to_string(ssh.join("config")).expect("config"), config, "the Include is added once");
    // A key gone: its stub goes.
    apply(&ssh, Some(&sock), std::slice::from_ref(&k1), Some(Reach::Everything));
    assert!(!ssh.join(stub_dir_name()).join(format!("{}.pub", stub_name(&k2))).exists());
    // Off: K2's file, stubs and Include line go; the person's config is as it was.
    let off = apply(&ssh, Some(&sock), &[k1], None);
    assert!(!off.on && off.problem.is_none(), "{off:?}");
    assert!(!ssh.join("config.d").join(conf_name()).exists());
    assert!(!ssh.join(stub_dir_name()).exists());
    assert_eq!(std::fs::read_to_string(ssh.join("config")).expect("config"), original);
    let _ = std::fs::remove_dir_all(&ssh);
}

#[test]
fn a_persons_computer_gets_the_block_inside_k2_sessions_only_and_a_linked_config_is_left_alone() {
    let ssh = scratch();
    let real = ssh.join("dotfiles-config");
    std::fs::write(&real, "Host x\n").expect("real");
    std::os::unix::fs::symlink(&real, ssh.join("config")).expect("link");
    let sock = PathBuf::from("/tmp/k2a-501-abcd1234/agent.sock");
    let a = apply(&ssh, Some(&sock), &[blob()], Some(Reach::K2Sessions));
    assert!(a.on && !a.included, "{a:?}");
    assert!(a.problem.as_deref().is_some_and(|p| p.contains("is a link")), "{a:?}");
    assert_eq!(std::fs::read_to_string(&real).expect("real"), "Host x\n", "a linked config is never edited");
    let conf = std::fs::read_to_string(ssh.join("config.d").join(conf_name())).expect("conf");
    assert!(conf.contains(&format!("Match exec \"test x${PASSPORT_AGENT_ENV} != x\"")), "{conf}");
    assert!(!conf.contains("Host *"));
    let _ = std::fs::remove_dir_all(&ssh);
}

#[test]
fn the_mode_is_stored_and_auto_when_unset() {
    let home = scratch();
    assert_eq!(mode(&home), Mode::Auto);
    set_mode(&home, Mode::On).expect("set");
    assert_eq!(mode(&home), Mode::On);
    set_mode(&home, Mode::Off).expect("set");
    assert_eq!(mode(&home), Mode::Off);
    let _ = std::fs::remove_dir_all(&home);
}

/// The real ssh reads the block: `ssh -G` with it as the config file.
/// Needs OpenSSH's `ssh` (fails loudly without it): run with --ignored.
#[test]
#[ignore = "needs OpenSSH's ssh; run with --ignored"]
fn live_ssh_reads_the_managed_block() {
    let ssh = scratch();
    let sock = ssh.join("agent.sock");
    let k = blob();
    apply(&ssh, Some(&sock), std::slice::from_ref(&k), Some(Reach::Everything));
    let conf = ssh.join("config.d").join(conf_name());
    let g = |env: Option<&str>| -> String {
        let mut c = std::process::Command::new("ssh");
        c.args(["-G", "-F"]).arg(&conf).arg("box.example");
        c.env_remove(PASSPORT_AGENT_ENV);
        if let Some(v) = env {
            c.env(PASSPORT_AGENT_ENV, v);
        }
        let o = c.output().expect("run ssh -G (the live test needs OpenSSH)");
        assert!(o.status.success(), "ssh -G: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).to_lowercase()
    };
    let out = g(None);
    assert!(out.contains(&format!("identityagent {}", sock.display()).to_lowercase()), "{out}");
    assert!(out.contains("identitiesonly yes"), "{out}");
    let stub = ssh.join(stub_dir_name()).join(stub_name(&k));
    assert!(out.contains(&format!("identityfile {}", stub.display()).to_lowercase()), "{out}");
    assert!(!out.contains("id_ed25519") && !out.contains("id_rsa"), "no default key file is tried: {out}");
    // A person's computer: the block only inside K2's sessions.
    apply(&ssh, Some(&sock), std::slice::from_ref(&k), Some(Reach::K2Sessions));
    assert!(!g(None).contains("identitiesonly yes"), "the person's own terminal keeps its own keys");
    assert!(g(Some("/tmp/x.sock")).contains("identitiesonly yes"), "inside a K2 session it applies");
    let _ = std::fs::remove_dir_all(&ssh);
}
