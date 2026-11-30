#!/usr/bin/env bash
# 0.46.20 one reader for forwarded headers: the bites. Each one gives back
# the old unconditional trust in one family of reader (the sign-in cookie's
# Secure, the cookie Origin gate, the login throttle's client address, the
# one-reader scan, the tunnel's splice into a --skin site's helper), runs the
# test that pins it, and expects it to FAIL; then
# the file is put back. Run on a compute node from a clean checkout of the
# branch: bash scripts/test/forwarded-host-bites.sh   (BITES=<words>: only
# the bites whose name holds them.)
set -uo pipefail
cd "$(dirname "$0")/../.."
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
pass=0; fail=0
bak="$(mktemp)"; log="$(mktemp)"

# bite <name> <file> <old> <new> <nextest target: lib | test:NAME> <nextest filter>
bite() {
    local name="$1" file="$2" old="$3" new="$4" target="$5" filter="$6"
    case "$name" in *"${BITES:-}"*) ;; *) return ;; esac
    cp "$file" "$bak"
    if ! python3 - "$file" "$old" "$new" <<'PY'
import sys
p, old, new = sys.argv[1:4]
s = open(p).read()
if s.count(old) != 1:
    sys.exit(1)
open(p, "w").write(s.replace(old, new, 1))
PY
    then
        echo "BITE $name: the line to break wasn't found once (stale bite)"; fail=$((fail + 1)); cp "$bak" "$file"; return
    fi
    local sel=(--lib)
    case "$target" in test:*) sel=(--test "${target#test:}") ;; esac
    if cargo nextest run --locked --profile ci -p k2-daemon "${sel[@]}" -E "test(/$filter/)" >"$log" 2>&1; then
        echo "BITE $name: NOT caught (the test still passes)"; fail=$((fail + 1))
    elif grep -q "error\[E" "$log"; then
        echo "BITE $name: didn't compile"; grep -E -A6 "error\[E" "$log" | head -20; fail=$((fail + 1))
    elif ! grep -qE "FAIL \[" "$log"; then
        echo "BITE $name: no test ran or failed (filter?)"; tail -15 "$log"; fail=$((fail + 1))
    else
        echo "BITE $name: caught ($(grep -cE 'FAIL \[' "$log") failing)"; pass=$((pass + 1))
    fi
    cp "$bak" "$file"
}

R=crates/k2-daemon/src/routes
EDGE=test:connect_login_edge_integration

# ── the root: the tunnel trusts forwarded headers without a signature ──
bite "root: an unsigned tunnel request is vouched for" "$R/forwarded.rs" \
    "                None => Voucher::Nobody," "                None => Voucher::Proxy," \
    lib "only_a_verified_signature_vouches_on_the_tunnel|origin_gate_on_the_tunnel_ignores_a_forwarded_host|throttle_client_is_the_signed_ip"

# ── family 1: the sign-in cookie's Secure (X-Forwarded-Proto) ──
# M1 (Kessel Steward): an https claim only makes the cookie stricter, so it
# counts signed or not. The bites take Secure away where a claim was made.
bite "cookie: an https claim needs a voucher" "$R/forwarded.rs" \
    "self.own_tls() || claims_https(headers_blob)" "self.own_tls() || (self.vouched() && claims_https(headers_blob))" \
    lib "cookie_secure_takes_any_https_claim_signed_or_not"
bite "cookie: the dispatcher ignores the https claim" "$R/dispatcher.rs" \
    "let request_secure = forwarded.secure(&req);" "let request_secure = forwarded.own_tls();" \
    "$EDGE" "an_https_claim_marks_the_sign_in_cookie_secure_signed_or_not"

# ── family 2: the cookie Origin gate (X-Forwarded-Host) ──
bite "origin: any forwarded host counts" "$R/forwarded.rs" \
    "        if !self.vouched() {
            return None;
        }
        first_forwarded_host(headers_blob)" "        first_forwarded_host(headers_blob)" \
    lib "origin_gate_on_the_tunnel_ignores_a_forwarded_host"
bite "origin: the gate reads X-Forwarded-Host raw" "$R/http.rs" \
    "if let Some(first) = facts.forwarded_host(headers_blob) {" \
    "if let Some(first) = extract_header(headers_blob, \"x-forwarded-host\").map(str::to_ascii_lowercase) {" \
    lib "origin_gate_on_the_tunnel_ignores_a_forwarded_host|every_forwarded_header_read_goes_through_the_one_reader"
bite "origin: the dispatcher's gate runs as a local caller" "$R/dispatcher.rs" \
    "super::http::cookie_origin_gate(cookie_gated, &headers_blob, &forwarded)" \
    "super::http::cookie_origin_gate(cookie_gated, &headers_blob, &super::forwarded::Facts::new(Ingress::Loopback, Some(std::net::IpAddr::from([127, 0, 0, 1])), &[]))" \
    "$EDGE" "the_origin_gate_on_the_tunnel_judges_by_the_real_host"

# ── family 3: the login throttle's client address (X-Forwarded-For) ──
bite "throttle: an unvouched X-Forwarded-For names the client" "$R/forwarded.rs" \
    "            Voucher::Nobody => None," "            Voucher::Nobody => rightmost_forwarded_ip(headers_blob)," \
    lib "throttle_client_is_the_signed_ip_never_a_forwarded_one|tunnel_connect_uses_attested_ip_not_headers"
bite "throttle: a tunnel login keys on X-Forwarded-For" "$R/dispatcher.rs" \
    "            .or(relay)
        {
            Some(ip) => ThrottleKey::Client(ip.to_string()),
            None => ThrottleKey::TunnelShared," "            .or(rightmost_forwarded_ip(headers_blob))
            .or(relay)
        {
            Some(ip) => ThrottleKey::Client(ip.to_string()),
            None => ThrottleKey::TunnelShared," \
    lib "tunnel_connect_uses_attested_ip_not_headers"

# ── family 4: the tunnel's splice into a --skin site's helper ──
bite "skin: the helper's splice passes the visitor's X-Forwarded-Proto" crates/k2-daemon/src/tunnel_tls_listener.rs \
    "    if helper {
        return Some(crate::client_ip::Mode::Door(client_ip));
    }" "    let _ = helper;" \
    lib "a_skin_sites_helper_sees_k2s_own_forwarded_proto|nested_rewrite_picks_the_door_for_a_skin_helper_only"
bite "skin: the gate's splice into the helper passes it too" crates/k2-daemon/src/site_gate/mod.rs \
    "let mode = crate::tunnel_tls_listener::nested_rewrite(&g.upstream, true, ip).await.unwrap_or(client_ip::Mode::Tunnel(ip));" \
    "let mode = client_ip::Mode::Tunnel(ip);" \
    lib "a_skin_sites_helper_sees_k2s_own_forwarded_proto"
bite "skin: the visitor's host, SSL, port and prefix claims reach the helper" crates/k2-daemon/src/client_ip.rs \
    "Rule::Https(_) => is_owned(norm) || DOOR_OWNED.contains(&norm)," \
    "Rule::Https(_) => is_owned(norm) || norm == \"x-forwarded-proto\"," \
    lib "a_skin_sites_helper_sees_k2s_own_forwarded_proto"

rm -f "$bak" "$log"
echo "bites: $pass caught, $fail not"
[ "$fail" -eq 0 ]
