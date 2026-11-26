//! `k5 tunnel zone-cert`: a certificate for this box's name in a zone
//! other than the platform's (multi-zone A3). The shell CLI has no such
//! verb: partner names are the native binary's only.
//!
//! - `zone-cert csr <zone> [--json]`: the CSR for that zone, made by the
//!   daemon from the box key (CN the box's name in the zone, SANs the name
//!   and the wildcard under it), printed as PEM. The key never leaves the
//!   box: only the CSR does.
//! - `zone-cert import <zone> <chain.pem | -> [--json]`: send the signed
//!   chain (a file, or stdin with `-`) to the daemon, which checks it (the
//!   box's key, the zone's names, in date) and serves it at once. A file
//!   that holds a private key is refused here, before anything is sent.
//!
//! Exit 0 done; 1 an error or a chain the daemon refused; 2 usage; 3 the
//! daemon refused by the box's state (the names switch off, no names list,
//! a zone that is not this box's, the platform zone) or a key in the file.

use crate::exit::Exit;
use crate::families::get;
use crate::out;
use crate::out::json::{self, Options, Text, Value};
use crate::prelude::Closing;
use crate::transport::{Call, Channel, Client};
use k2_client::cli_name;

/// The routes.
pub const CSR: &str = "/cli/tunnel/zone-cert/csr";
pub const IMPORT: &str = "/cli/tunnel/zone-cert/import";

/// The usage lines, on stderr, then exit 2.
pub const USAGE: [&str; 3] = [
    concat!(
        "Usage: ",
        cli_name!(),
        " tunnel zone-cert <csr <zone>|import <zone> <chain.pem|->> [--json]"
    ),
    "  csr     print this box's CSR for its name in <zone> (the key stays on this box)",
    "  import  check a signed chain for <zone> and serve it (stdin with -)",
];

/// What the words after `zone-cert` ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ZoneCert {
    Csr {
        zone: String,
        json: bool,
    },
    Import {
        zone: String,
        from: String,
        json: bool,
    },
    Usage,
}

/// The words after `zone-cert`.
pub fn parse(rest: &[&str]) -> ZoneCert {
    let json = rest.contains(&"--json");
    let words: Vec<&str> = rest.iter().copied().filter(|w| *w != "--json").collect();
    if words.iter().any(|w| w.starts_with("--")) {
        return ZoneCert::Usage;
    }
    match words.as_slice() {
        ["csr", zone] if !zone.is_empty() => ZoneCert::Csr {
            zone: zone.to_string(),
            json,
        },
        ["import", zone, from] if !zone.is_empty() && !from.is_empty() => ZoneCert::Import {
            zone: zone.to_string(),
            from: from.to_string(),
            json,
        },
        _ => ZoneCert::Usage,
    }
}

/// True when `text` holds a private key in PEM form.
pub fn holds_private_key(text: &str) -> bool {
    text.contains("PRIVATE KEY-----")
}

fn body(pairs: Vec<(&str, &str)>) -> String {
    let pairs = pairs
        .into_iter()
        .map(|(k, v)| (Text::from(k), Value::Str(Text::from(v))))
        .collect();
    json::to_string(&Value::Object(pairs), &Options::default()).unwrap_or_default()
}

fn read_chain(from: &str) -> Result<String, String> {
    let mut text = String::new();
    if from == "-" {
        use std::io::Read;
        std::io::stdin()
            .read_to_string(&mut text)
            .map_err(|e| format!("read stdin: {e}"))?;
    } else {
        text = std::fs::read_to_string(from).map_err(|e| format!("read {from}: {e}"))?;
    }
    Ok(text)
}

fn err_line(msg: &str) {
    out::stderr_line(&format!(concat!(cli_name!(), " tunnel zone-cert: {}"), msg));
}

/// Run one form. `Usage` is the caller's (it returns before a client).
pub fn run(client: &mut Client, closing: &mut Closing, form: ZoneCert) -> Exit {
    let (endpoint, payload, json_out, csr) = match form {
        ZoneCert::Usage => return Exit::Usage,
        ZoneCert::Csr { zone, json } => (CSR, body(vec![("zone", &zone)]), json, true),
        ZoneCert::Import { zone, from, json } => {
            let chain = match read_chain(&from) {
                Ok(c) => c,
                Err(e) => {
                    err_line(&e);
                    return Exit::Error;
                }
            };
            if holds_private_key(&chain) {
                err_line("the file holds a private key; refused (send only the certificate chain; the key stays on this box)");
                return Exit::Refused;
            }
            (
                IMPORT,
                body(vec![("zone", &zone), ("chain", &chain)]),
                json,
                false,
            )
        }
    };
    let passport = client.passport().is_some();
    let resp = match client.call(Channel::Tcp, endpoint, Call::PostJson(payload.as_bytes())) {
        Ok(r) => r,
        Err(e) => {
            err_line(&e.to_string());
            return Exit::from_curl(e.curl_code());
        }
    };
    closing.answer(&resp, passport);
    let raw = String::from_utf8_lossy(&resp.body).into_owned();
    read_answer(resp.status, &raw, json_out, csr)
}

/// A string field of an object, if it is one.
fn text(pairs: &[(Text, Value)], k: &str) -> Option<String> {
    match get(pairs, k) {
        Some(Value::Str(t)) => t.as_str().map(str::to_string),
        _ => None,
    }
}

/// Print one answer and say how it ended.
pub fn read_answer(status: u16, raw: &str, json_out: bool, csr: bool) -> Exit {
    let parsed = json::parse(raw);
    let obj = match &parsed {
        Ok(Value::Object(pairs)) => pairs.as_slice(),
        _ => {
            err_line(&format!(
                "the daemon answered HTTP {status}: {}",
                raw.trim()
            ));
            return Exit::Error;
        }
    };
    if status != 200 {
        let (code, hint) = match get(obj, "error") {
            Some(Value::Object(e)) => (text(e, "code"), text(e, "hint")),
            Some(Value::Str(t)) => (None, t.as_str().map(str::to_string)),
            _ => (None, None),
        };
        let line = match (code, hint) {
            (Some(c), Some(h)) => format!("{h} ({c})"),
            (Some(c), None) => c,
            (None, Some(h)) => h,
            (None, None) => format!("the daemon answered HTTP {status}"),
        };
        err_line(&line);
        return if status == 409 {
            Exit::Refused
        } else {
            Exit::Error
        };
    }
    if json_out {
        return match out::stdout(&format!("{}\n", raw.trim_end())) {
            Ok(()) => Exit::Ok,
            Err(e) => out::after_stdout_error(&e),
        };
    }
    let zone = text(obj, "zone").unwrap_or_default();
    let shown = if csr {
        match text(obj, "csr") {
            Some(c) => c,
            None => {
                err_line("the daemon's answer has no csr");
                return Exit::Error;
            }
        }
    } else {
        let names: Vec<String> = match get(obj, "names") {
            Some(Value::Array(a)) => a
                .iter()
                .filter_map(|v| match v {
                    Value::Str(t) => t.as_str().map(str::to_string),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        format!(
            "Installed and serving the certificate for {zone} ({}).\n",
            names.join(", ")
        )
    };
    match out::stdout(&shown) {
        Ok(()) => Exit::Ok,
        Err(e) => out::after_stdout_error(&e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_takes_the_two_forms_and_nothing_else() {
        assert_eq!(
            parse(&["csr", "partner.example"]),
            ZoneCert::Csr {
                zone: "partner.example".into(),
                json: false
            }
        );
        assert_eq!(
            parse(&["import", "partner.example", "-", "--json"]),
            ZoneCert::Import {
                zone: "partner.example".into(),
                from: "-".into(),
                json: true
            }
        );
        for bad in [
            &[][..],
            &["csr"][..],
            &["csr", "a.example", "extra"][..],
            &["import", "a.example"][..],
            &["import", "a.example", "f", "--force"][..],
            &["revoke", "a.example"][..],
        ] {
            assert_eq!(parse(bad), ZoneCert::Usage, "{bad:?}");
        }
    }

    #[test]
    fn a_key_in_the_file_is_found() {
        assert!(holds_private_key(
            "-----BEGIN PRIVATE KEY-----\nAA\n-----END PRIVATE KEY-----\n"
        ));
        assert!(holds_private_key("x\n-----BEGIN EC PRIVATE KEY-----\n"));
        assert!(!holds_private_key(
            "-----BEGIN CERTIFICATE-----\nAA\n-----END CERTIFICATE-----\n"
        ));
    }

    #[test]
    fn a_state_refusal_is_exit_3_and_a_bad_chain_exit_1() {
        let refused = r#"{"ok":false,"error":{"code":"names_switch_off","hint":"off"}}"#;
        assert_eq!(read_answer(409, refused, false, true), Exit::Refused);
        let bad = r#"{"ok":false,"error":{"code":"key_mismatch","hint":"not this box's key"}}"#;
        assert_eq!(read_answer(400, bad, false, false), Exit::Error);
        assert_eq!(read_answer(500, "not json", false, false), Exit::Error);
        assert_eq!(
            read_answer(200, r#"{"zone":"a.example"}"#, false, true),
            Exit::Error,
            "no csr"
        );
    }

    #[test]
    fn the_body_is_json_with_the_chain_escaped() {
        let b = body(vec![("zone", "a.example"), ("chain", "line1\nline2\"")]);
        let Ok(Value::Object(pairs)) = json::parse(&b) else {
            panic!("not an object: {b}")
        };
        assert_eq!(text(&pairs, "zone").as_deref(), Some("a.example"));
        assert_eq!(text(&pairs, "chain").as_deref(), Some("line1\nline2\""));
    }
}
