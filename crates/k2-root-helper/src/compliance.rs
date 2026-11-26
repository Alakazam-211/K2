//! `compliance` namespace, protocol 20 (`namespaces.compliance`): the SOC 2
//! report card's one root read (build pack `build-k5-report-card-r0-v1`
//! §4.12, B-11). Contract, constants and the parser: [`k2_root_proto::compliance`].
//!
//! `compliance nft-input-policy` (daemon class, no argument, no stdin, no
//! lock):
//! - runs exactly `/usr/sbin/nft -j list chains` through
//!   [`Exec::run_capped`](crate::ctx::Exec::run_capped): at most 64 KiB of
//!   stdout is read (past it: `truncated`, `nft` killed), `nft` is killed
//!   after 5 s, and its stderr is drained unread; when it wrote any, one
//!   fixed line is logged ([`STDERR_LOG_LINE`]) and nothing else;
//! - parses the output here and answers only the input base chains'
//!   family, table, name, hook and policy;
//! - reads `/proc/net/ip_tables_names` and `/proc/net/ip6_tables_names`
//!   (fixed paths) for legacy table names only.
//!
//! Nothing from the caller reaches the argv or a path.

use std::io::Read;
use std::time::Duration;

use k2_root_proto::compliance::{
    input_chains, legacy_names, ERR_NFT_FAILED, ERR_NFT_MISSING, ERR_PARSE, ERR_TIMEOUT, ERR_TRUNCATED,
    LEGACY_IPV4, LEGACY_IPV6, LEGACY_MAX_BYTES, NFT, NFT_ARGS, NFT_MAX_BYTES, NFT_TIMEOUT_MS, STDERR_LOG_LINE,
};
use serde_json::{json, Value};

use crate::ctx::{Ctx, Fail, HResult};

/// `compliance nft-input-policy`.
pub fn nft_input_policy(ctx: &Ctx) -> HResult<Value> {
    let legacy = json!({"ipv4": legacy(ctx, LEGACY_IPV4), "ipv6": legacy(ctx, LEGACY_IPV6)});
    let args: Vec<String> = NFT_ARGS.iter().map(|a| a.to_string()).collect();
    let out = match ctx
        .exec
        .run_capped(NFT, &args, NFT_MAX_BYTES, Duration::from_millis(NFT_TIMEOUT_MS))
    {
        Ok(o) => o,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(Fail::state(ERR_NFT_MISSING)),
        Err(_) => return Err(Fail::io(ERR_NFT_FAILED)),
    };
    // One fixed line, none of the bytes (C-f).
    if out.stderr_written {
        ctx.audit.line(STDERR_LOG_LINE);
    }
    if out.truncated {
        return Err(Fail::io(ERR_TRUNCATED));
    }
    if out.timed_out {
        return Err(Fail::io(ERR_TIMEOUT));
    }
    if out.status != Some(0) {
        return Err(Fail::io(ERR_NFT_FAILED));
    }
    let chains = input_chains(&out.stdout).map_err(|_| Fail::io(ERR_PARSE))?;
    Ok(json!({
        "chains": chains,
        "legacy": legacy,
        "bytes": out.stdout.len(),
    }))
}

/// The table names in one fixed legacy file; none when it's missing (the
/// legacy modules aren't loaded) or unreadable.
fn legacy(ctx: &Ctx, abs: &str) -> Vec<String> {
    let Ok(f) = std::fs::File::open(ctx.p(abs)) else {
        return Vec::new();
    };
    let mut buf = Vec::new();
    let _ = f.take(LEGACY_MAX_BYTES as u64).read_to_end(&mut buf);
    legacy_names(&buf)
}
