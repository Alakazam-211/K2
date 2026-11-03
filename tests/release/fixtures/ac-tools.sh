# shellcheck shell=bash
# ac-tools.sh — sourced by the Authenticode tests. Gets the pinned JRE and jsign,
# checked against the same sha256 install.sh pins (read from it, so the two can't
# drift), into $K2SIGN_AC_TOOLS, or a folder under $1. A failed download or a wrong
# sum fails the test; nothing is skipped.
#   ac_tools_fetch <work dir>     sets JRE_TGZ, JSIGN_JAR
ac_tools_fetch() {
    local work="$1" inst d url sha
    inst="$(dirname "${BASH_SOURCE[0]}")/../../../scripts/k2sign/install.sh"
    d="${K2SIGN_AC_TOOLS:-$work/ac-tools}"
    mkdir -p "$d"
    _ac_var() { sed -n "s/^$1=\"\(.*\)\"$/\1/p" "$inst"; }
    JRE_TGZ="$d/jre.tgz"
    JSIGN_JAR="$d/jsign.jar"
    url="$(_ac_var JRE_TGZ_URL)"; sha="$(_ac_var JRE_TGZ_SHA256)"
    if [ ! -s "$JRE_TGZ" ] || [ "$(shasum -a 256 "$JRE_TGZ" | awk '{print $1}')" != "$sha" ]; then
        curl -fsSL --retry 3 -o "$JRE_TGZ" "$url" || { echo "FAIL: can't download $url" >&2; exit 1; }
    fi
    [ "$(shasum -a 256 "$JRE_TGZ" | awk '{print $1}')" = "$sha" ] || { echo "FAIL: the JRE download is not the pinned $sha" >&2; exit 1; }
    url="$(_ac_var JSIGN_URL)"; sha="$(_ac_var JSIGN_SHA256)"
    if [ ! -s "$JSIGN_JAR" ] || [ "$(shasum -a 256 "$JSIGN_JAR" | awk '{print $1}')" != "$sha" ]; then
        curl -fsSL --retry 3 -o "$JSIGN_JAR" "$url" || { echo "FAIL: can't download $url" >&2; exit 1; }
    fi
    [ "$(shasum -a 256 "$JSIGN_JAR" | awk '{print $1}')" = "$sha" ] || { echo "FAIL: the jsign download is not the pinned $sha" >&2; exit 1; }
}

# ac_make_pki <dir>: a throwaway root, a code-signing issuer and leaves, and a TSA.
# Writes ca-root.pem, inter.pem, chain.pem, other-root.pem, tsa.pem, tsa.key,
# good.p12 (O=LZTEK, LLC), wrong.p12 (O=Wrong Co), longer.p12 (O=LZTEK, LLC Evil),
# noeku.p12 (right name, not for code signing), otherchain.p12 (right name, chained
# to a root nobody pinned), all with the password in store.pass, alias fixture.
ac_make_pki() {
    local d="$1" o=/usr/bin/openssl
    (
        cd "$d"
        cat > x.cnf <<'EOF'
[ca]
basicConstraints = critical,CA:TRUE
keyUsage = critical,keyCertSign,cRLSign
[leaf]
basicConstraints = critical,CA:FALSE
keyUsage = critical,digitalSignature
extendedKeyUsage = codeSigning
[noeku]
basicConstraints = critical,CA:FALSE
keyUsage = critical,digitalSignature
[tsa]
basicConstraints = critical,CA:FALSE
keyUsage = critical,digitalSignature
extendedKeyUsage = critical,timeStamping
EOF
        # LibreSSL's req ignores -subj when the config has its own DN, so each
        # certificate gets a little config. That also takes the comma in O as it is.
        mk_csr() { # <name> <O> <CN>
            printf '[req]\ndistinguished_name = dn\nprompt = no\n[dn]\nO = %s\nCN = %s\n' "$2" "$3" > "$1.subj"
            "$o" genrsa -out "$1.key" 2048 2>/dev/null
            "$o" req -new -key "$1.key" -config "$1.subj" -out "$1.csr" 2>/dev/null
        }
        mk_ca() { # <name> <O> <CN> [<issuer name>]
            mk_csr "$1" "$2" "$3"
            if [ $# -eq 4 ]; then
                "$o" x509 -req -in "$1.csr" -CA "$4.pem" -CAkey "$4.key" -set_serial "$RANDOM$RANDOM" -days 3650 -sha256 -extfile x.cnf -extensions ca -out "$1.pem" 2>/dev/null
            else
                "$o" x509 -req -in "$1.csr" -signkey "$1.key" -days 3650 -sha256 -extfile x.cnf -extensions ca -out "$1.pem" 2>/dev/null
            fi
        }
        mk_leaf() { # <name> <O> <CN> <issuer> <ext>
            mk_csr "$1" "$2" "$3"
            "$o" x509 -req -in "$1.csr" -CA "$4.pem" -CAkey "$4.key" -set_serial "$RANDOM$RANDOM" -days 30 -sha256 -extfile x.cnf -extensions "$5" -out "$1.pem" 2>/dev/null
        }
        mk_p12() { # <name> <chain file>
            "$o" pkcs12 -export -inkey "$1.key" -in "$1.pem" -certfile "$2" -name fixture -out "$1.p12" \
                -passout file:store.pass -keypbe PBE-SHA1-3DES -certpbe PBE-SHA1-3DES 2>/dev/null
        }
        printf 'k2-fixture-store-pass-and-token' > store.pass
        mk_ca ca-root "K2 Test" "K2 Test Root"
        mk_ca inter "K2 Test" "K2 Test Issuer CS" ca-root
        cat inter.pem > chain.pem
        mk_leaf tsa "K2 Test" "K2 Test TSA" ca-root tsa
        # Subjects as Microsoft sets them: CN and O both the legal name, with its comma.
        mk_leaf good "LZTEK, LLC" "LZTEK, LLC" inter leaf
        mk_leaf wrong "Wrong Co" "Wrong Co" inter leaf
        mk_leaf longer "LZTEK, LLC Evil" "LZTEK, LLC" inter leaf
        mk_leaf noeku "LZTEK, LLC" "LZTEK, LLC" inter noeku
        mk_ca other-root "Other" "Other Root"
        mk_ca other-inter "K2 Test" "K2 Test Issuer CS" other-root
        mk_leaf otherchain "LZTEK, LLC" "LZTEK, LLC" other-inter leaf
        cat other-inter.pem > other-chain.pem
        for n in good wrong longer noeku; do mk_p12 "$n" chain.pem; done
        mk_p12 otherchain other-chain.pem
    )
    for n in good wrong longer noeku otherchain; do
        [ -s "$d/$n.p12" ] || { echo "FAIL: fixture $n.p12 was not made" >&2; exit 1; }
    done
}
