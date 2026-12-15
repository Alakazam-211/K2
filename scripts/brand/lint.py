#!/usr/bin/env python3
"""The name policy for a brand: its command, its aliases, its id and its
product name, each checked on its own rules.

    bash scripts/brand.sh lint <brand folder> [--live] [--hosted] [--ship] [--registry <file>]
    bash scripts/brand.sh lint --name <command> [--product <name>] [--registry <file>]

A brand has two names that are never made from each other: the product's
(prose and screens) and the command's (anything a person or agent types).

The command, each alias and the brand id:
  shape    ^[a-z][a-z0-9]{1,11}$: lowercase letters and digits, a letter
           first, 2 to 12 long (Windows ignores case; our helpers are
           <name>-<part>; the env prefix is <NAME>_)
  ours     k2, k5, k2so, kessel, k0-k9, ks, kz, or a name starting k2 or
           k5: our names, their look-alikes, and every <name>-<part>
           helper of ours
  hard     on the hard list of brand/reserved-names.txt
  unique   another brand we hold has it as an id, a command or an alias
  registry a brand in the registry (--registry) has it as its command or
           its id
  text     a bare word of our own text (the default build's outputs:
           cli/k2, cli/text, the goldens, the CLI catalog): a word rule
           could not rewrite or check it, and an agent could not read it
  soft     on the soft list (a package index, or an env prefix other
           tools read), unless signed off (below)
The product:
  product  empty, longer than 40, a control character, or space at an end
  ours     K2, K5 or Kessel, as the product or a word of it
  unique   another brand we hold has it as its product (any case)
  registry a brand in the registry has it as its product (any case)
  text     the product, whole, is in our own text
Ours (brand/k2, brand/k5 in this repo) are checked for shape only.

A soft collision passes when the brand folder holds collision-ok.toml with
both sign-offs for that name (K2's ruling 6):

    [[ok]]
    name = "<the name>"
    k2 = "<K2's sign-off: where and when>"
    steward = "<the Kessel Steward's sign-off: where and when>"
    why = "<why the collision is fine>"

--live adds the checks a written list can't make, on this build host:
  host     the name resolves in bash (command -v, type -a), in zsh
           (whence -a) when zsh is here, and on Windows in PowerShell
           (Get-Command), pwsh and where.exe: anything found is refused
  package  Homebrew's formulae (names, aliases, old names and the programs
           they install, from its formula.json), Debian's file index
           (usr/bin, bin, usr/sbin), Arch's pkgfile and winget when they
           are here: a hit is a soft collision (it needs the sign-off)
The live checks fail loudly when a source can't be read: a name is never
called free without its check. Their sources can be pointed elsewhere
(BRAND_LINT_BREW_JSON, BRAND_LINT_DEBIAN_CONTENTS:
a URL, file:// too); the tests use that, and are offline.

--registry <file> also checks the names against the brands we have
reserved for distributors, whose brand files we never hold. The file is
private (it never goes in this repo) and only our onboarding passes it.
One brand per line, tab-separated:

    <command><TAB><product><TAB><brand id>

Blank lines and lines starting with # are skipped; any other line that is
not three fields, or a command or id not of the command's shape, stops the
lint. The row whose brand id is the brand being linted is that brand's own
reservation and is not a collision. A missing file stops the lint: a name
is never called free without its check.

Every brand's other fields are checked for their shapes (the same shapes
crates/k2-brand's reader refuses): a table or key it does not know
(unknown), a value of the wrong shape (shape: URLs https, domains in lower
case, emails, minisign key lines, colours #RRGGBB, relative folders), and a
[machine] home of its own with the default brand's app ids (machine: two
homes would share launchd labels and keychain items; the ids are made from
[package] bundle_id).

A table or key about the root helper's keys (root_helper, root_helper_keys,
...) is refused (roothelper): every brand's build ships our signed root
helper.

[control] is all six keys or none (control). On our brands it is held to
the bash CLI's own copy of the Connect address (cli/src/connect.sh):
brand/k2's connect must be the bash copy's (bash), and another brand of
ours sets [control] only to brand/k2's endpoints with k2.dev made k5.dev
(bash; brand/k5 since 0.47.6), which the shell copy's zone swap follows,
until the bash CLI reads the brand file.

A brand that isn't ours (anything but brand/k2 and brand/k5 in this repo:
is_ours, the rule crates/k2-brand/src/ours.rs keeps) sets every field whose
default names us or reaches us, to a value of its own: SETS_ITS_OWN, the
same list crates/k2-brand refuses at build time. Left out (required) or set
to the default brand's own value (ours), a partner's build would show our
company, our sign-in name, our site, our support or contact address or our
source repo, or take our updates. A link there may be "" (none). The fields in SETS_ON_PURPOSE
(mail.postal, the phone app, the nameservers, the App update host and
control.connect, which brings all six of [control]) are required too, but
may be ours.

Such a brand also keeps its names apart from ours and from its own boxes:
zones.app (the sign-in edge, where a password is typed) is not k2.dev or
k5.dev nor under either (password); zones.label is not either; the host of
links.site and the domains of the support and contact addresses and of
mail.system_from are not the sign-in zone nor under it, nor ours, and in
the box zone only the zone itself or one reserved label under it, never
edge (the control plane's own record); the sign-in zone is outside the
box zone or one reserved label under it, never edge (subzone); a label
zones.reserved lists (the brand's own existing names) is never the
sign-in zone nor a host of its nameservers or [control] under the
box zone (reserved); no value anywhere in its file names k2.dev (k2dev; its
[control] and its nameservers may name k5.dev, our shared services). In
every brand zones.app is not zones.label (zones), and its edge keys are no
other brand file's in brand/ (shared); a brand that isn't ours carries
none of ours (ours), and --hosted refuses the template's test-only edge key
(testkey). EDGE_KEYS_RULE says what the edge keys are and how they are
kept. control.claim_keys (optional, never inherited; [] is none) holds the
keys a first-owner claim is signed with: in every brand no kid of ours
(k2-edge-, k5-edge-), none of our dashboard's keys and none of a sign-in
edge key (the brand's own or ours), by kid or by key (claimkeys); our
brands hold none (ours); and no other brand file's edge or claim key
(shared). CLAIM_KEYS_RULE says what they are and how they are kept.
zones.reserved (optional, never inherited) lists the brand's own extra
reserved labels: one lower-case DNS label each, none twice (shape), none
already reserved by the control plane's list or rules and never edge
(reserved); our brands hold none (ours). The control plane's list is
reservedLabels of crates/k2-brand/data/names-vectors.json, and
label_is_reserved keeps its rules as crates/k2-brand/src/reserved.rs does.
One finding per field: the first rule it breaks.

control.account_db (optional) is the account database bases, exact https
origins (https://<domain>[:<port>], nothing after), none twice (shape):
the first is the default account server and a relay list may serve only
these. Our brands take the default brand's, whose first must be the bash
CLI's own copy (cli/src/connect-account.sh) (bash). A brand that isn't
ours lists its own or none (none: no account server), never inherited:
nothing under k2.dev (k2dev) and none of the default brand's but our
shared one under k5.dev (ours). control.account_db_anon_key (optional) is
their public anon key, a JWT (shape): our brands take the default brand's,
which must be the bash CLI's own copy (bash); a brand that isn't ours names
its own or none, never the default brand's (ours). In every brand its JWT
payload must carry the role anon, never service_role (anonrole). One
finding per field: the first rule it breaks.

[look] mark (optional) is the logo of the web renderer's top-left menu
button, and [look] favicons (optional) the folder of its browser-tab icons:
both inside the brand folder (shape). The files themselves (file): the mark
an .svg or a .png of at most 64 KiB; the folder holds favicon.ico,
favicon-16.png, favicon-32.png, apple-touch-icon.png (180), icon-192.png and
icon-512.png, each PNG of its size, and may hold favicon.svg, nothing else,
each at most 128 KiB. An SVG has no script, no event handler and no link out
of itself. scripts/brand-values.mjs reads them by the same rules
(BRAND_ICON_RULES), and scripts/brand/favicons.py makes the folder from a
brand's own SVG and PNG. Left out, the renderer shows K2's own.

--hosted also checks a brand (not ours) as the brand of a hosted box: every
other field such a box needs is set (hosted), the links that may not be
none are not "", none of them is the default brand's own value (ours), and
its update keys are not the distributor template's test-only key (testkey).

--ship checks the brand file of a build that is meant to ship: no edge or
claim key's kid names a placeholder (placeholder; brand/k5's stand-in edge
key until K2 Web sends the relays' keys). Without --ship the brand file as
it is passes, so a rehearsal build still lints; scripts/brand/k5-build.sh
asks --ship unless K5_REHEARSAL=1.

--name checks one command name (and --product one product) against the
brands this repo holds and prints `<name><TAB><answer>`: the first rule it
breaks in the order above, or `ok`. Exit 0 when nothing is refused, 1 when
something is, 2 for a usage error.
"""
import gzip
import io
import json
import os
import re
import shutil
import subprocess
import sys
import urllib.request

try:
    import tomllib
except ImportError:  # Python before 3.11
    sys.exit("brand lint: needs Python 3.11 or newer (tomllib)")

HERE = os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
SHAPE = re.compile(r"[a-z][a-z0-9]{1,11}")
OURS = {"k2", "k5", "k2so", "kessel", "ks", "kz"} | {f"k{d}" for d in range(10)}
OUR_IDS = {"k2", "k5", "k5-preview"}
# An id of ours may join two command-shaped words with one dash (the
# preview's folder, brand/k5-preview); an id is never typed as a command.
OUR_ID_SHAPE = re.compile(r"[a-z][a-z0-9]{1,11}(-[a-z0-9]{1,12})?")
OUR_PRODUCT_WORDS = ("K2", "K5", "Kessel")
# Our helper programs, <command>-<part>: a brand's <name>-<part> may not be one.
OUR_HELPERS = (
    "k2-daemon", "k2-ptyd", "k2-root-helper", "k2-node", "k2-app-engine", "k2-approve",
    "k2-export", "k2-deskd", "k2-deckrender", "k2-scenerender", "k2-signer", "k2-open",
    "k2-pg-helper", "k2-mail-helper", "k5-cli",
)
# The default build's outputs: what our own text prints.
TEXT_PLACES = ("cli/k2", "cli/text", "tests/golden", "src/shared/cli-catalog.generated.json")
# Homebrew's formula list: one object per formula. (formula_names.txt is a
# file brew writes in its local cache, not one the API serves.)
BREW_JSON = "https://formulae.brew.sh/api/formula.json"
DEBIAN_CONTENTS = "https://deb.debian.org/debian/dists/stable/main/Contents-amd64.gz"


def reserved():
    hard, soft = {}, {}
    with open(os.path.join(HERE, "brand", "reserved-names.txt"), encoding="utf-8") as f:
        for n, line in enumerate(f, 1):
            line = line.rstrip("\n")
            if not line or line.startswith("#"):
                continue
            cols = line.split("\t")
            if len(cols) != 3 or cols[1] not in ("hard", "soft"):
                sys.exit(f"brand lint: brand/reserved-names.txt:{n}: not <name> <hard|soft> <sources>: {line!r}")
            (hard if cols[1] == "hard" else soft)[cols[0]] = cols[2]
    return hard, soft


def read_brand(folder):
    path = os.path.join(folder, "brand.toml")
    with open(path, "rb") as f:
        doc = tomllib.load(f)
    try:
        return {
            "folder": os.path.realpath(folder),
            "id": doc["id"],
            "product": doc["names"]["product"],
            "name": doc["cli"]["name"],
            "aliases": [a["name"] for a in doc["cli"].get("aliases", [])],
        }
    except (KeyError, TypeError) as e:
        sys.exit(f"brand lint: {path}: no {e}")


def held():
    """The brands this repo holds."""
    out = []
    top = os.path.join(HERE, "brand")
    for d in sorted(os.listdir(top)):
        if os.path.isfile(os.path.join(top, d, "brand.toml")):
            out.append(read_brand(os.path.join(top, d)))
    return out


def is_ours(brand):
    return brand["id"] in OUR_IDS and brand["folder"] == os.path.realpath(os.path.join(HERE, "brand", brand["id"]))


def signoffs(folder):
    path = os.path.join(folder, "collision-ok.toml")
    if not os.path.isfile(path):
        return {}
    with open(path, "rb") as f:
        doc = tomllib.load(f)
    ok = {}
    for row in doc.get("ok", []):
        if all(isinstance(row.get(k), str) and row[k].strip() for k in ("name", "k2", "steward", "why")):
            ok[row["name"]] = row
        else:
            sys.exit(f"brand lint: {path}: every [[ok]] needs name, k2, steward and why")
    return ok


_text_cache = {}

# An escape in a string of our text (JSON goldens and the catalog, printf and
# echo -e strings in cli/k2): \n, \t, \r, \", \\, \/, \b, \f, \a, \e, \v,
# \', \uXXXX, \xHH, after any run of backslashes. It is read as a
# separator, so "\n2. CONNECT USERS" is the step "2.", not the word n2.
TEXT_ESCAPE = re.compile(r"\\+(?:u[0-9A-Fa-f]{4}|x[0-9A-Fa-f]{2}|[ntrbfaev\"'/\\])")


def word_rx(word, case):
    """`word` standing as a word (no letter, digit or _ on either side)."""
    return re.compile(r"(?<![A-Za-z0-9_])" + re.escape(word) + r"(?![A-Za-z0-9_])", 0 if case else re.I)


def stands_in(rx, line):
    """Whether `rx` (word_rx) finds its word in `line` once escapes are separators."""
    return bool(rx.search(TEXT_ESCAPE.sub(" ", line)))


def text_hits(word, case):
    """Lines of our own text where `word` stands as a word: (count, first)."""
    key = (word, case)
    if key in _text_cache:
        return _text_cache[key]
    rx = word_rx(word, case)
    # The prefilter can only let through more lines than the rule, never
    # fewer: TEXT_ESCAPE only puts spaces in place of escapes, so a word the
    # rule finds is a literal run of the raw line; and without `case`,
    # casefold() is wider than re.I (it folds the Kelvin sign to k and the
    # long s to s, as re.I matches them).
    needle = word if case else word.casefold()
    count, first = 0, None
    for place in TEXT_PLACES:
        top = os.path.join(HERE, place)
        files = [top] if os.path.isfile(top) else []
        for dirpath, dirnames, filenames in os.walk(top):
            dirnames.sort()
            files += [os.path.join(dirpath, n) for n in sorted(filenames)]
        for path in files:
            with open(path, encoding="utf-8", errors="replace") as f:
                for n, line in enumerate(f, 1):
                    # The word's letters first (cheap), then the rule.
                    if (needle in (line if case else line.casefold())) and stands_in(rx, line):
                        count += 1
                        if first is None:
                            first = f"{os.path.relpath(path, HERE)}:{n}"
    _text_cache[key] = (count, first)
    return count, first


def read_registry(path):
    """The reserved brands: [{"name", "product", "id"}] from a private file."""
    rows = []
    try:
        f = open(path, encoding="utf-8")
    except OSError as e:
        sys.exit(f"brand lint: can't read the registry {path} ({e.strerror}): the registry check did not run")
    with f:
        for n, line in enumerate(f.read().split("\n"), 1):
            if not line.strip() or line.startswith("#"):
                continue
            cols = line.split("\t")
            if len(cols) != 3 or not all(c.strip() for c in cols):
                sys.exit(f"brand lint: {path}:{n}: not <command> <product> <brand id>, tab-separated")
            name, product, bid = (c.strip() for c in cols)
            if not SHAPE.fullmatch(name) or not SHAPE.fullmatch(bid):
                sys.exit(f"brand lint: {path}:{n}: the command and the id must match ^[a-z][a-z0-9]{{1,11}}$")
            rows.append({"name": name, "product": product, "id": bid})
    return rows


def registry_findings(names, product, own_id, registry):
    """(what, value, rule, why) for each name or the product a reserved
    brand other than `own_id` already has."""
    out = []
    for r in registry:
        if r["id"] == own_id:
            continue
        for what, name in names:
            for kind in ("name", "id"):
                if name == r[kind]:
                    shown = "command" if kind == "name" else "id"
                    out.append((what, name, "registry", f"the reserved brand {r['id']} has it as its {shown}"))
        if product is not None and product.casefold() == r["product"].casefold():
            out.append(("product", product, "registry", f"the reserved brand {r['id']} has it as its product"))
    return out


def name_findings(name, what, others, hard, soft, ok):
    """(rule, why) for every rule `name` breaks, in the order of the header."""
    out = []
    if not SHAPE.fullmatch(name):
        return [("shape", f"{name!r} must match ^[a-z][a-z0-9]{{1,11}}$")]
    if name in OURS or name.startswith(("k2", "k5")):
        out.append(("ours", "one of our names or a look-alike"))
    elif any(h.startswith(name + "-") for h in OUR_HELPERS):
        out.append(("ours", "its helpers would be named like ours"))
    if name in hard:
        out.append(("hard", hard[name]))
    for b in others:
        for kind, value in (("id", b["id"]), ("command", b["name"])) + tuple(("alias", a) for a in b["aliases"]):
            if value == name:
                out.append(("unique", f"brand {b['id']} has it as its {kind}"))
    count, first = text_hits(name, True)
    if count:
        out.append(("text", f"a word in {count} line(s) of our own text, first {first}"))
    if name in soft:
        if name in ok:
            pass
        else:
            out.append(("soft", f"{soft[name]}: needs K2's and the Kessel Steward's sign-off in collision-ok.toml"))
    return out


def product_findings(product, others):
    out = []
    if not product or len(product) > 40 or product != product.strip() or any(ord(c) < 32 or ord(c) == 127 for c in product):
        return [("product", "1 to 40 characters, no control character, no space at either end")]
    for word in OUR_PRODUCT_WORDS:
        if re.search(r"(?<![A-Za-z0-9_])" + re.escape(word) + r"(?![A-Za-z0-9_])", product, re.I):
            out.append(("ours", f"has our product word {word}"))
    for b in others:
        if b["product"].casefold() == product.casefold():
            out.append(("unique", f"brand {b['id']} has it as its product"))
    count, first = text_hits(product, True)
    if count:
        out.append(("text", f"in {count} line(s) of our own text, first {first}"))
    return out


# ── the other fields ──────────────────────────────────────────────────

# The tables a brand file may hold, and the keys of each one this lint
# knows. [cli] and [package] are checked by their own readers; [update] and
# [pins] are lists of keys.
TABLES = {
    "names": ("product", "short", "company", "lockup", "server", "login"),
    "cli": None,
    "package": None,
    "update": ("keys",),
    "zones": ("label", "app", "nameservers", "edge_keys", "reserved"),
    "control": ("connect", "cert", "push", "relay", "relay_list", "web_api", "claim_keys", "account_db",
                "account_db_anon_key"),
    "feeds": ("daemon", "downloads", "app_updates"),
    "machine": ("home", "binary_prefix", "unit_prefix", "port_offset", "env_prefix"),
    "install": ("agent_hooks", "system_helpers", "takeover", "path_links"),
    "look": ("icons", "accent", "mark", "favicons"),
    "links": ("site", "support_email", "contact_email", "repo", "support_url", "terms", "privacy",
              "dashboard", "feedback"),
    "mail": ("system_from", "system_from_name", "postal", "postal_code"),
    "phone": ("bundle_id", "team_id", "push_topic"),
    "sew": ("call_name",),
    "agent": ("server_name", "server_handle"),
}
# Each field's shape. "url?" is an https URL or "" (none).
FIELD_SHAPES = {
    "names.short": "name", "names.company": "name", "names.lockup": "name",
    "names.server": "name", "names.login": "name",
    "zones.label": "domain", "zones.app": "domain", "zones.nameservers": "domains",
    "zones.edge_keys": "edgekeys", "control.claim_keys": "claimkeys", "zones.reserved": "labels",
    "control.account_db": "origins", "control.account_db_anon_key": "anonkey",
    "control.connect": "url", "control.cert": "url", "control.push": "url",
    "control.relay": "domain", "control.relay_list": "url", "control.web_api": "url",
    "feeds.daemon": "url", "feeds.downloads": "url", "feeds.app_updates": "url?",
    "update.keys": "keys",
    "machine.home": "home", "machine.binary_prefix": "prefix", "machine.unit_prefix": "prefix",
    "machine.port_offset": "offset", "machine.env_prefix": "envprefix",
    "install.agent_hooks": "bool", "install.system_helpers": "bool", "install.takeover": "bool",
    "install.path_links": "bool",
    "look.icons": "path", "look.accent": "colour", "look.mark": "markfile", "look.favicons": "inside",
    "links.site": "url", "links.support_email": "email", "links.contact_email": "email",
    "links.repo": "url", "links.support_url": "url?",
    "links.terms": "url?", "links.privacy": "url?", "links.dashboard": "url?", "links.feedback": "url?",
    "mail.system_from": "from", "mail.system_from_name": "name", "mail.postal": "bool",
    "mail.postal_code": "postalcode",
    "cli.no_bash": "bool",
    "phone.bundle_id": "rdns", "phone.team_id": "team", "phone.push_topic": "rdns",
    "sew.call_name": "name",
    "agent.server_name": "name",
    "agent.server_handle": "prefix",
}
# What a brand that isn't ours sets to a value of its own, and what it sets
# to any value: the lists crates/k2-brand/src/brand_file.rs keeps (K2's
# ruling, B7). look.icons joins SETS_ON_PURPOSE once something reads it;
# until then only --hosted asks for it.
SETS_ITS_OWN = (
    "package.bundle_id", "machine.home",
    "names.company", "names.login", "zones.label", "zones.app", "zones.edge_keys", "links.site",
    "links.support_email",
    "links.contact_email", "links.repo", "links.dashboard", "links.feedback", "feeds.daemon",
    "feeds.downloads",
    "package.update_feed", "update.keys",
)
SETS_ON_PURPOSE = ("mail.postal", "phone.bundle_id", "phone.team_id", "phone.push_topic",
                   "zones.nameservers", "feeds.app_updates", "control.connect")
# The zones that are ours. A brand that isn't ours names no box, sign-in
# edge, site or mail under them (crates/k2-brand's OUR_ZONES).
OUR_ZONES = ("k2.dev", "k5.dev")
# Postal codes no brand may take: postal-sdk's RESERVED_CODES and
# RESERVED_LABELS (crates/k2-brand brand_file_mail.rs RESERVED_POSTAL_CODES,
# the same list; its test reads this line).
RESERVED_POSTAL_CODES = ("k2", "k5", "postal", "bot", "dev", "test", "example", "invalid", "local", "localhost", "brand", "www", "api", "app", "admin", "dashboard", "account", "billing", "k2c", "connect", "mail", "smtp", "ns1", "ns2", "status", "help", "support", "blog", "docs", "k2-relay-probe", "cert", "relay", "edge", "frps", "db", "db-staging", "supabase", "dl", "postalbot", "frp", "acme", "probe")
# The control plane's canonical names vectors, the one copy in this repo:
# its reservedLabels is the shared reserved list (crates/k2-brand reads the
# same file).
NAMES_VECTORS = os.path.join("crates", "k2-brand", "data", "names-vectors.json")
# Labels the control plane writes directly under every partner box zone
# (crates/k2-brand's ZONE_OWN_LABELS): edge.<zone>, which every server's
# name points at.
ZONE_OWN_LABELS = ("edge",)
_SHARED_RESERVED = []


def shared_reserved():
    """The control plane's reservedLabels, from NAMES_VECTORS."""
    if not _SHARED_RESERVED:
        path = os.path.join(HERE, NAMES_VECTORS)
        try:
            with open(path, encoding="utf-8") as f:
                labels = json.load(f)["reservedLabels"]
        except (OSError, ValueError, KeyError, TypeError) as e:
            sys.exit(f"brand lint: can't read reservedLabels from {NAMES_VECTORS} ({e}): the reserved-label checks did not run")
        if not labels or not all(isinstance(x, str) for x in labels):
            sys.exit(f"brand lint: {NAMES_VECTORS} reservedLabels is not a list of labels")
        _SHARED_RESERVED.extend(labels)
    return _SHARED_RESERVED


def label_is_reserved(label, extras=()):
    """The control plane's rule (crates/k2-brand/src/reserved.rs): the apex
    ("" or @), a leading _, fewer than 3 characters, all digits, the turn-
    prefix, the shared list, or one of the brand's extras. ASCII case does
    not matter."""
    lab = "".join(c.lower() if c.isascii() else c for c in label)
    return (lab in ("", "@") or lab.startswith("_") or len(lab) < 3 or (lab.isascii() and lab.isdigit())
            or lab.startswith("turn-") or lab in shared_reserved() or lab in extras)
# The rule for zones.edge_keys, word for word as crates/k2-brand's
# EDGE_KEYS_RULE (its test reads this line).
EDGE_KEYS_RULE = "zones.edge_keys is the trust root for password logins: a box takes a password login only when the sign-in edge signed it with one of these keys. Each private half is generated on the machine where the edge runs (our relays, for a brand that isn't ours), one key per app zone; it is never put in a repo, a CI log, a command's arguments or a message, and only the edge proxy's user can read it. Its custody is recorded: who generated it, where, and how it rotates. A rotation adds the new kid first and removes the old one after. Each key is the brand's own: never one of ours, never another brand's"
# The rule for control.claim_keys, word for word as crates/k2-brand's
# CLAIM_KEYS_RULE (its test reads this line).
CLAIM_KEYS_RULE = "control.claim_keys are the keys the shared control plane signs a server's first-owner claim with, for a brand that isn't ours: a server makes its first owner login only from a claim signed by one of these keys over its own full name. Empty, there is no claim door. Each private half is sealed (a TPM2 or a KMS) where the control plane signs; it is never in an env var, a plain file the service user can read, a repo, a CI log, a command's arguments or a message. Its custody is recorded: who generated it, where, and how it rotates. A rotation adds the new kid first and removes the old one after; a revoked kid is refused through the edge-key revocation list. Each key is the brand's own: never one of our dashboard or sign-in edge keys, never the brand's own sign-in edge key, never another brand's. Our brands hold none"
# The kid prefixes of our own edge and dashboard keys, and our dashboard's
# public keys (crates/k2-brand's OUR_KID_PREFIXES, OUR_DASHBOARD_PUBKEYS).
OUR_KID_PREFIXES = ("k2-edge-", "k5-edge-")
OUR_DASHBOARD_PUBKEYS = ("FYeIcpLWpX6Wdc5NquR99Syc6hShaYsppFF9hMiaKVs=",)
# A value that names k2.dev: the name itself or a name under it, in any case.
NAMES_K2_DEV = re.compile(r"(?<![a-z0-9-])k2\.dev(?![a-z0-9-])(?!\.[a-z0-9-])", re.IGNORECASE)
# What a hosted box of a brand (not ours) needs set. The links in
# HOSTED_SOME may not be "" either; the fields in HOSTED_NOT_OURS may not
# be the default brand's own value.
HOSTED = (
    "names.company", "names.login", "zones.label", "package.update_feed",
    "update.keys", "feeds.daemon", "feeds.downloads", "look.icons", "links.site",
    "links.support_email", "links.contact_email", "links.repo", "links.support_url", "links.terms",
    "links.privacy", "links.dashboard", "links.feedback", "mail.postal",
)
HOSTED_SOME = ("links.support_url", "links.terms", "links.privacy")
HOSTED_NOT_OURS = (
    "names.company", "names.login", "zones.label", "package.update_feed", "update.keys",
    "feeds.daemon", "feeds.downloads", "links.site", "links.support_email", "links.contact_email",
    "links.repo", "links.support_url", "links.terms", "links.privacy", "links.dashboard",
    "links.feedback",
)
# Every brand's build ships our signed root helper (K2's ruling): a brand
# file names no root-helper key.
ROOT_HELPER_REFUSED = ("the root helper runs as root and is signed only by K5's release keys; partner "
                       "builds ship ours (a new owner decision is needed if a partner runs its own servers)")
# install.takeover is on only in brand k5 from this repo (crates/k2-brand
# brand_file_takeover.rs, TAKEOVER_BRAND and TAKEOVER_REFUSED: the same
# rule and words).
TAKEOVER_BRAND = "k5"
TAKEOVER_REFUSED = ("install.takeover = true is only for brand k5 from this repo: no other build takes K2's place "
                    "on first launch (leave it out or set it false)")
# With the takeover on, the home is reached by .k2, the name the move leaves
# as a link (TAKEOVER_HOME and TAKEOVER_HOME_REFUSED there: the same words).
TAKEOVER_HOME = ".k2"
TAKEOVER_HOME_REFUSED = ("install.takeover = true needs machine.home = \".k2\": the move renames ~/.k2 to ~/.k5 and "
                         "leaves ~/.k2 as a link to it, so every program finds the home through .k2 and a refused move "
                         "boots on ~/.k2 as it is, never on a fresh ~/.k5")
# A brand that is not ours builds no shell CLI into its programs.
NO_BASH_REFUSED = ("must not be false: a partner's daemon and k5 carry and run no shell CLI (cli/k2), no "
                   "copy and no fallback; the k5 program is the command (leave it out or set it true)")
# [control] is all six or none (K2's ruling).
CONTROL = ("relay", "relay_list", "connect", "cert", "push", "web_api")
# The bash CLI's own copy of control.connect: only our default brand runs
# the bash CLI, so brand/k2's [control] must match it, and no other brand
# of ours may set [control], until the bash CLI reads the brand file.
BASH_CONNECT = ("cli/src/connect.sh", re.compile(r"^_envn_into K2_CONNECT_BASE CONNECT_BASE (\S+)$"))
# The bash CLI's own copy of the default account server: brand/k2's first
# control.account_db base must match it.
BASH_ACCOUNT_DB = ("cli/src/connect-account.sh", re.compile(r'^_K2_SUPABASE_URL="([^"]+)"$'))
# The refusal for an anon key whose payload does not carry the role anon,
# word for word as crates/k2-brand's NOT_ANON.
NOT_ANON = "this is not an anon key; never put a service_role key in a brand file"
BASH_ANON_KEY = ("cli/src/connect-account.sh", re.compile(r'^_K2_SUPABASE_ANON_KEY="([^"]+)"$'))
# The distributor template's [update] key is made only for tests: a
# hosted brand that ships it is refused.
TEMPLATE_BRAND = os.path.join("templates", "distributor", "brand", "brand.toml")
DOMAIN_LABEL = re.compile(r"[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?")
URL_PATH = re.compile(r"(/[!#-&(-;=?-\[\]-_a-~]*)?")


def is_domain(v):
    labels = v.split(".")
    return (len(v) <= 253 and len(labels) >= 2 and all(DOMAIN_LABEL.fullmatch(l) for l in labels)
            and labels[-1].isalpha() and labels[-1].isascii())


def is_origin(v):
    """https://<domain>[:<port>], the domain in lower case, nothing after."""
    if not isinstance(v, str) or not v.startswith("https://"):
        return False
    host, colon, port = v[len("https://"):].partition(":")
    port_ok = not colon or (port.isdigit() and port.isascii() and not port.startswith("0") and 0 < int(port) < 65536)
    return is_domain(host) and port_ok


def is_url(v):
    if not v.startswith("https://"):
        return False
    rest = v[len("https://"):]
    host, slash, path = rest.partition("/")
    return is_domain(host) and URL_PATH.fullmatch(slash + path) is not None


def minisign_key_id(line):
    """minisign's key id of a public key line, or None when it is not one."""
    import base64, binascii
    if not re.fullmatch(r"[A-Za-z0-9+/]+={0,2}", line or "") or len(line) % 4:
        return None
    try:
        raw = base64.b64decode(line, validate=True)
    except (binascii.Error, ValueError):
        return None
    if len(raw) != 42 or raw[:2] != b"Ed":
        return None
    return f"{int.from_bytes(raw[2:10], 'little'):016X}"


def key_problem(keys):
    if not isinstance(keys, list) or not keys:
        return "a list of { role, key_id, pubkey } tables, at least one"
    seen = set()
    for i, k in enumerate(keys):
        if not isinstance(k, dict) or set(k) != {"role", "key_id", "pubkey"}:
            return f"[{i}] must be a table of role, key_id and pubkey"
        if not all(isinstance(k[x], str) for x in k):
            return f"[{i}]: role, key_id and pubkey are strings"
        if k["role"] not in ("primary", "backup"):
            return f"[{i}].role {k['role']!r} must be primary or backup"
        got = minisign_key_id(k["pubkey"])
        if got is None:
            return f"[{i}].pubkey is not a minisign public key line"
        if got != k["key_id"]:
            return f"[{i}].key_id {k['key_id']!r} is not the pubkey's key id ({got})"
        if got in seen:
            return f"lists {got} twice"
        seen.add(got)
    if keys[0]["role"] != "primary":
        return "must start with a primary key"
    return None


def edge_keys_problem(keys, may_be_empty=False):
    if not isinstance(keys, list) or not (keys or may_be_empty):
        return "a list of { kid, pubkey } tables" + (" (empty: none)" if may_be_empty else ", at least one")
    import base64, binascii
    kids, lines = set(), set()
    for i, k in enumerate(keys):
        if not isinstance(k, dict) or set(k) != {"kid", "pubkey"} or not all(isinstance(k[x], str) for x in k):
            return f"[{i}] must be a table of kid and pubkey, both strings"
        if not re.fullmatch(r"[A-Za-z0-9._-]{1,64}", k["kid"]):
            return f"[{i}].kid {k['kid']!r} must be 1 to 64 letters, digits, dots, dashes and underscores"
        raw = b""
        if re.fullmatch(r"[A-Za-z0-9+/]+={0,2}", k["pubkey"]) and len(k["pubkey"]) % 4 == 0:
            try:
                raw = base64.b64decode(k["pubkey"], validate=True)
            except (binascii.Error, ValueError):
                raw = b""
        if len(raw) != 32:
            return f"[{i}].pubkey is not an Ed25519 public key: standard base64 of 32 bytes"
        if k["kid"] in kids:
            return f"lists the kid {k['kid']} twice"
        if k["pubkey"] in lines:
            return f"lists one key twice ({k['kid']} and another kid): every kid has its own key"
        kids.add(k["kid"])
        lines.add(k["pubkey"])
    return None


def shape_problem(shape, v, ours):
    """Why `v` is not of `shape`, or None."""
    if shape == "bool":
        return None if isinstance(v, bool) else "true or false"
    if shape == "keys":
        return key_problem(v)
    if shape == "edgekeys":
        return edge_keys_problem(v)
    if shape == "claimkeys":
        return edge_keys_problem(v, may_be_empty=True)
    if shape == "labels":
        # An entry already reserved, or edge, is the reserved rule's
        # (reserved_findings), as crates/k2-brand reads it first.
        if not isinstance(v, list) or not all(isinstance(x, str) for x in v):
            return 'a list of labels (["shop"]; empty: none)'
        new = [x for x in v if x not in ZONE_OWN_LABELS and not label_is_reserved(x)]
        bad = next((x for x in new if not DOMAIN_LABEL.fullmatch(x) or len(x) > 63), None)
        if bad is not None:
            return f"a list of DNS labels in lower case ({bad!r} is not one)"
        return None if len(set(new)) == len(new) else "a list of labels, none twice"
    if shape == "anonkey":
        ok = (isinstance(v, str) and len(v) <= 4096 and len(v.split(".")) == 3
              and all(re.fullmatch(r"[A-Za-z0-9_-]+", part) for part in v.split(".")))
        return None if ok else "an anon key: a JWT, three base64url parts joined by dots (leave it out for none)"
    if shape == "origins":
        if not isinstance(v, list) or not all(isinstance(x, str) for x in v):
            return "a list of https origins (empty: no account server)"
        bad = next((x for x in v if not is_origin(x)), None)
        if bad is not None:
            return f"a list of https origins: https://<domain>[:<port>], in lower case, with nothing after it ({bad!r} is not one)"
        return None if len(set(v)) == len(v) else "a list of https origins, none twice"
    if shape == "domains":
        if not isinstance(v, list) or len(v) < 2 or not all(isinstance(x, str) for x in v):
            return "a list of two or more domain names in lower case"
        bad = next((x for x in v if not is_domain(x)), None)
        if bad is not None:
            return f"a list of domain names in lower case ({bad!r} is not one)"
        return None if len(set(v)) == len(v) else "a list of domain names, none twice"
    if shape == "postalcode":
        if not isinstance(v, str):
            return 'a string ("" for none)'
        if v in RESERVED_POSTAL_CODES:
            return "a code that isn't reserved on the Postal network"
        return None if v == "" or re.fullmatch(r"[a-z][a-z0-9]{1,15}", v) else 'a Postal code: 2 to 16 of a-z 0-9, a letter first ("" for none)'
    if shape == "offset":
        ok = isinstance(v, int) and not isinstance(v, bool) and (v == 0 or 4 <= v <= 120)
        return None if ok else "0 or 4 to 120 (the fixed ports 38471-38474 move by it)"
    if not isinstance(v, str):
        return "a string"
    if shape == "url?" and v == "":
        return None
    if shape == "envprefix":
        if v in ("K5", "K2", "K2SO"):
            return "a prefix of the brand's own (K5, K2 and K2SO are the registry's: leave it out to read those)"
        return None if re.fullmatch(r"[A-Z][A-Z0-9]{1,11}", v) else "^[A-Z][A-Z0-9]{1,11}$"
    if v == "":
        return "not empty"
    if shape == "name":
        ok = len(v) <= 40 and v == v.strip() and not any(ord(c) < 32 or 127 <= ord(c) <= 159 for c in v)
        return None if ok else "one line of 1 to 40 characters with no space at either end"
    if shape == "domain":
        return None if is_domain(v) else "a domain name in lower case (example.invalid)"
    if shape in ("url", "url?"):
        return None if is_url(v) else "an https URL: https://<domain>[/<path>]"
    if shape == "email":
        local, at, domain = v.partition("@")
        ok = at and re.fullmatch(r"[A-Za-z0-9._+-]+", local) and is_domain(domain)
        return None if ok else "an email address: <name>@<domain>"
    if shape == "from":
        local, at, domain = v.partition("@")
        if at and domain == "{server}":
            v = f"{local}@server.invalid"
        local, at, domain = v.partition("@")
        ok = at and re.fullmatch(r"[A-Za-z0-9._+-]+", local) and is_domain(domain)
        return None if ok else "an email address: <name>@{server} or <name>@<domain>"
    if shape == "colour":
        return None if re.fullmatch(r"#[0-9A-Fa-f]{6}", v) else "a colour in hex: #RRGGBB"
    if shape in ("markfile", "inside"):
        parts = v.split("/")
        ok = not v.startswith("/") and "\\" not in v and all(parts) and not any(ord(c) < 32 for c in v)
        if not ok or "." in parts or ".." in parts:
            return "a path inside the brand folder: relative, parts split by /, no . or .."
        if shape == "markfile" and not v.endswith((".svg", ".png")):
            return "an .svg or a .png file"
        return None
    if shape == "path":
        parts = v.split("/")
        ok = not v.startswith("/") and "\\" not in v and all(parts) and not any(ord(c) < 32 for c in v)
        if ok and not ours and ".." in parts:
            return "a folder inside the brand folder (no ..)"
        return None if ok else "a folder from the brand folder: relative, parts split by /"
    if shape == "rdns":
        return None if re.fullmatch(r"[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*)+", v) else "a reverse-DNS id in lower case (com.example.app)"
    if shape == "team":
        return None if re.fullmatch(r"[A-Z0-9]{10}", v) else "an Apple team id: 10 capital letters and digits"
    if shape == "home":
        return None if re.fullmatch(r"\.[a-z][a-z0-9]{1,11}(-[a-z0-9]{1,12})?", v) else "a dot and a name: ^\\.[a-z][a-z0-9]{1,11}(-[a-z0-9]{1,12})?$"
    if shape == "prefix":
        return None if SHAPE.fullmatch(v) else "^[a-z][a-z0-9]{1,11}$"
    raise AssertionError(shape)


# The web renderer's logo and browser-tab icons ([look] mark and favicons):
# the same rules as scripts/brand-values.mjs BRAND_ICON_RULES.
MARK_MAX = 64 * 1024
FAVICON_MAX = 128 * 1024
# Each favicon file: (kind, PNG size or None, required).
FAVICON_FILES = {
    "favicon.ico": ("ico", None, True),
    "favicon-16.png": ("png", 16, True),
    "favicon-32.png": ("png", 32, True),
    "apple-touch-icon.png": ("png", 180, True),
    "icon-192.png": ("png", 192, True),
    "icon-512.png": ("png", 512, True),
    "favicon.svg": ("svg", None, False),
}
PNG_MAGIC = b"\x89PNG\r\n\x1a\n"
SVG_REFUSED = (
    (re.compile(rb"<script", re.I), "a <script>"),
    (re.compile(rb"<foreignObject", re.I), "a <foreignObject>"),
    (re.compile(rb"\son[a-z]+\s*=", re.I), "an event handler (on...=)"),
    (re.compile(rb"href\s*=\s*[\"'](?!#)", re.I), "a link out of itself (href not #...)"),
    (re.compile(rb"url\(\s*[\"']?(?!#)", re.I), "a url() out of itself"),
    (re.compile(rb"<!ENTITY|<!DOCTYPE", re.I), "a DOCTYPE or ENTITY"),
)


def image_problem(data, kind, size=None):
    """Why `data` is not a `kind` image (png, svg, ico) of `size`, or None."""
    if kind == "png":
        if not data.startswith(PNG_MAGIC) or data[12:16] != b"IHDR" or len(data) < 24:
            return "is not a PNG"
        w, h = int.from_bytes(data[16:20], "big"), int.from_bytes(data[20:24], "big")
        if size is not None and (w, h) != (size, size):
            return f"is {w}x{h}, not {size}x{size}"
        return None
    if kind == "ico":
        if len(data) < 6 or data[:4] != b"\x00\x00\x01\x00" or int.from_bytes(data[4:6], "little") == 0:
            return "is not an ICO file"
        return None
    if kind == "svg":
        try:
            text = data.decode("utf-8")
        except UnicodeDecodeError:
            return "is not UTF-8 text"
        if "<svg" not in text:
            return "is not an SVG (no <svg>)"
        for rx, what in SVG_REFUSED:
            if rx.search(data):
                return f"holds {what}"
        return None
    raise AssertionError(kind)


def icon_findings(doc, folder):
    """(field, rule, why) for the files [look] mark and favicons name, when
    their paths are of their shape."""
    out = []
    look = doc.get("look") if isinstance(doc.get("look"), dict) else {}
    mark = look.get("mark")
    if isinstance(mark, str) and shape_problem("markfile", mark, False) is None:
        path = os.path.join(folder, mark)
        why = None
        if not os.path.isfile(path) or os.path.islink(path):
            why = "is not a file in the brand folder"
        elif os.path.getsize(path) > MARK_MAX:
            why = f"is {os.path.getsize(path)} bytes, more than {MARK_MAX}"
        else:
            with open(path, "rb") as f:
                why = image_problem(f.read(), "svg" if mark.endswith(".svg") else "png")
        if why:
            out.append(("look.mark", "file", f"{mark!r} {why}"))
    fav = look.get("favicons")
    if isinstance(fav, str) and shape_problem("inside", fav, False) is None:
        d = os.path.join(folder, fav)
        if not os.path.isdir(d) or os.path.islink(d):
            out.append(("look.favicons", "file", f"{fav!r} is not a folder in the brand folder"))
            return out
        names = sorted(os.listdir(d))
        extra = [n for n in names if n not in FAVICON_FILES]
        missing = [n for n, (_, _, req) in FAVICON_FILES.items() if req and n not in names]
        if extra:
            out.append(("look.favicons", "file", f"{fav!r} holds {', '.join(extra)}, which it does not know "
                                                 f"(it knows {', '.join(FAVICON_FILES)})"))
            return out
        if missing:
            out.append(("look.favicons", "file", f"{fav!r} has no {', '.join(missing)}"))
            return out
        for n in names:
            kind, size, _ = FAVICON_FILES[n]
            path = os.path.join(d, n)
            why = None
            if not os.path.isfile(path) or os.path.islink(path):
                why = "is not a file"
            elif os.path.getsize(path) > FAVICON_MAX:
                why = f"is {os.path.getsize(path)} bytes, more than {FAVICON_MAX}"
            else:
                with open(path, "rb") as f:
                    why = image_problem(f.read(), kind, size)
            if why:
                out.append(("look.favicons", "file", f"{fav}/{n} {why}"))
                return out
    return out


def read_doc(folder):
    with open(os.path.join(folder, "brand.toml"), "rb") as f:
        return tomllib.load(f)


def field_value(doc, field):
    """(set, value) of `table.key` in a brand file."""
    table, _, key = field.partition(".")
    t = doc.get(table)
    if not isinstance(t, dict) or key not in t:
        return False, None
    return True, t[key]


def bash_copy(copy, what):
    """(where, value) of one of the bash CLI's own copies."""
    rel, rx = copy
    with open(os.path.join(HERE, rel), encoding="utf-8") as f:
        for n, line in enumerate(f, 1):
            m = rx.match(line.rstrip("\n"))
            if m:
                return f"{rel}:{n}", m.group(1)
    sys.exit(f"brand lint: no {what} line in {rel}: the check of our [control] against the bash CLI did not run")


def bash_connect():
    """(where, url) of the bash CLI's copy of the Connect address."""
    return bash_copy(BASH_CONNECT, "`_envn_into K2_CONNECT_BASE CONNECT_BASE <url>`")


def test_only_keys():
    """The distributor template's [update] keys: (key ids, key lines)."""
    path = os.path.join(HERE, TEMPLATE_BRAND)
    try:
        with open(path, "rb") as f:
            keys = tomllib.load(f)["update"]["keys"]
    except (OSError, KeyError, TypeError) as e:
        sys.exit(f"brand lint: can't read the template's test-only key from {TEMPLATE_BRAND} ({e}): "
                 "the --hosted key check did not run")
    return {k["key_id"] for k in keys}, {k["pubkey"] for k in keys}


def k5_twin(v):
    """An endpoint of ours with its k2.dev host made k5.dev (the host is
    k2.dev or ends with .k2.dev), else None."""
    if not isinstance(v, str):
        return None
    scheme, sep, rest = v.partition("://")
    if not sep:
        scheme, rest = "", v
    host, slash, path = rest.partition("/")
    if host == "k2.dev":
        host = "k5.dev"
    elif host.endswith(".k2.dev"):
        host = host[: -len("k2.dev")] + "k5.dev"
    else:
        return None
    return (scheme + "://" if sep else "") + host + slash + path


def control_findings(doc, brand_id, ours, default_id, default=None):
    out = []
    t = doc.get("control")
    if not isinstance(t, dict):
        return out
    for k in CONTROL:
        if k not in t:
            out.append((f"control.{k}", "control",
                        f"a brand that sets [control] sets all six ({', '.join(CONTROL)}); this one is left out"))
    if ours:
        where, url = bash_connect()
        if brand_id != default_id:
            # Another brand of ours sets [control] only to the default's
            # endpoints under k5.dev (k5_twin): the bash CLI's copy follows
            # them through its zone swap (cli/src/connect.sh).
            dt = (default or {}).get("control") or {}
            for k in CONTROL:
                want = k5_twin(dt.get(k))
                if k in t and t.get(k) != want:
                    out.append((f"control.{k}", "bash",
                                f"our brand {brand_id} sets [control] only to the default brand's ({default_id}) "
                                f"endpoints under k5.dev: {want!r}, not {t.get(k)!r} (the bash CLI's copy is {where} "
                                "and follows only that swap)"))
        else:
            if t.get("connect") != url:
                out.append(("control.connect", "bash",
                            f"{t.get('connect')!r} is not the bash CLI's copy {url!r} ({where}); "
                            "change both, or teach the bash CLI to read the brand file first"))
            dbs = t.get("account_db")
            where, url = bash_copy(BASH_ACCOUNT_DB, '`_K2_SUPABASE_URL="<url>"`')
            first = dbs[0] if isinstance(dbs, list) and dbs else None
            if first != url:
                out.append(("control.account_db", "bash",
                            f"its first base {first!r} is not the bash CLI's default account server {url!r} ({where}); "
                            "change both, or teach the bash CLI to read the brand file first"))
            where, key = bash_copy(BASH_ANON_KEY, '`_K2_SUPABASE_ANON_KEY="<key>"`')
            if t.get("account_db_anon_key") != key:
                out.append(("control.account_db_anon_key", "bash",
                            f"is not the bash CLI's anon key ({where}); "
                            "change both, or teach the bash CLI to read the brand file first"))
    return out


def account_db_findings(doc, default):
    """(field, rule, why) for a brand that isn't ours: its control.account_db
    names nothing under k2.dev (k2dev) and none of the default brand's bases
    but our shared one under k5.dev (ours), so one of ours never arrives by a
    relay list or a default."""
    present, dbs = field_value(doc, "control.account_db")
    if not present or shape_problem("origins", dbs, False):
        return []
    _, theirs = field_value(default, "control.account_db")
    f = "control.account_db"
    for v in dbs:
        if NAMES_K2_DEV.search(v):
            return [(f, "k2dev", f"lists {v}, which names k2.dev: a brand that isn't ours lists its own account "
                                 "database, or our shared one under k5.dev")]
        host = v[len("https://"):].split(":")[0]
        if v in (theirs or []) and our_zone_of(host) != "k5.dev":
            return [(f, "ours", f"lists {v}, the default brand's own account database: a brand that isn't ours lists "
                                "its own, or our shared one under k5.dev")]
    return []


def has_anon_role(key):
    """Whether the JWT key's payload (its second part, base64url without
    padding) is a JSON object with exactly one role, the string anon. A key
    named twice in one object (readers differ on which wins) or a \\u sequence
    is refused, as crates/k2-brand refuses them."""
    import base64, binascii
    parts = key.split(".") if isinstance(key, str) else []
    if len(parts) != 3 or not parts[1] or "=" in parts[1]:
        return False

    def no_duplicates(pairs):
        names = [k for k, _ in pairs]
        if len(set(names)) != len(names):
            raise ValueError("a key named twice")
        return dict(pairs)

    def no_constant(word):
        raise ValueError(f"{word} is not JSON")

    try:
        text = base64.urlsafe_b64decode(parts[1] + "=" * (-len(parts[1]) % 4)).decode("utf-8")
        if "\\u" in text:
            return False
        payload = json.loads(text, object_pairs_hook=no_duplicates, parse_constant=no_constant)
    except (binascii.Error, ValueError, UnicodeDecodeError):
        return False
    return isinstance(payload, dict) and payload.get("role") == "anon"


def anon_role_findings(doc):
    """(field, rule, why) in every brand: an anon key of the right shape
    whose payload does not carry the role anon (anonrole)."""
    present, key = field_value(doc, "control.account_db_anon_key")
    if not present or shape_problem("anonkey", key, False) or has_anon_role(key):
        return []
    return [("control.account_db_anon_key", "anonrole", NOT_ANON)]


def anon_key_findings(doc, default):
    """(field, rule, why) for a brand that isn't ours: its
    control.account_db_anon_key is its own, never the default brand's."""
    present, key = field_value(doc, "control.account_db_anon_key")
    _, ours = field_value(default, "control.account_db_anon_key")
    if present and isinstance(key, str) and key == ours:
        return [("control.account_db_anon_key", "ours",
                 "is the default brand's own anon key: a brand that isn't ours names its own account server's key, "
                 "or none (left out: no apikey is sent)")]
    return []


def not_ours_findings(doc, default):
    """(field, rule, why) for a brand that isn't ours: each field of
    SETS_ITS_OWN or SETS_ON_PURPOSE it leaves out (required), and each field
    of SETS_ITS_OWN it sets to the default brand's own value (ours)."""
    out = []
    for field in SETS_ITS_OWN + SETS_ON_PURPOSE:
        if not field_value(doc, field)[0]:
            why = ("a brand that isn't ours sets its own (the default brand's would show ours)"
                   if field in SETS_ITS_OWN else
                   "a brand that isn't ours sets it on purpose (the default brand's is ours)")
            out.append((field, "required", f"is missing: {why}"))
    for field in SETS_ITS_OWN:
        present, v = field_value(doc, field)
        _, theirs = field_value(default, field)
        if not present:
            continue
        if field == "update.keys":
            ours_keys = theirs if isinstance(theirs, list) else []
            for k in v if isinstance(v, list) else []:
                for o in ours_keys:
                    if isinstance(k, dict) and isinstance(o, dict) and (
                            k.get("key_id") == o.get("key_id") or k.get("pubkey") == o.get("pubkey")):
                        out.append((field, "ours", f"holds the default brand's own update key {o.get('key_id')}: "
                                                   "a brand that isn't ours sets its own"))
            continue
        if field == "zones.edge_keys":
            for k, (who, o) in same_edge_keys(v, our_edge_keys(default)):
                out.append((field, "ours", f"holds {who}'s own edge key {o.get('kid')} (by its kid or its key): "
                                           f"a brand that isn't ours sets its own. {EDGE_KEYS_RULE}"))
            continue
        if v != "" and v == theirs:
            out.append((field, "ours", f"is the default brand's own value {json.dumps(v)}: "
                                       "a brand that isn't ours sets its own"))
    # The server's agent: its own name, or left out for the neutral one
    # (crates/k2-brand NEUTRAL_SERVER_AGENT); never ours.
    for field, neutral in (("agent.server_name", "Server Assistant"), ("agent.server_handle", "assistant")):
        present, v = field_value(doc, field)
        _, theirs = field_value(default, field)
        if present and v == theirs:
            out.append((field, "ours", f"is the default brand's own value {json.dumps(v)}: a brand that "
                                       f"isn't ours names its own server agent, or leaves it out for "
                                       f"the neutral one ({neutral})"))
    return out


def same_edge_keys(mine, theirs):
    """(my key, (whose, their key)) for each of `mine` that shares a kid or
    a key with one of `theirs` ([(whose, key)])."""
    out = []
    for k in mine if isinstance(mine, list) else []:
        for who, o in theirs:
            if isinstance(k, dict) and isinstance(o, dict) and (
                    k.get("kid") == o.get("kid") or k.get("pubkey") == o.get("pubkey")):
                out.append((k, (who, o)))
    return out


def our_edge_keys(default):
    """[(whose, key)]: the edge keys of our brands (brand/k2, brand/k5,
    brand/k5-preview), each its own or, left out, the default brand's."""
    _, base = field_value(default, "zones.edge_keys")
    out = [("the default brand", k) for k in base or []]
    for bid in sorted(OUR_IDS):
        folder = os.path.join(HERE, "brand", bid)
        if bid == default.get("id") or not os.path.isfile(os.path.join(folder, "brand.toml")):
            continue
        present, keys = field_value(read_doc(folder), "zones.edge_keys")
        if present:
            out += [(f"brand {bid}", k) for k in keys or []]
    return out


def at_or_under(host, zone):
    return host == zone or host.endswith("." + zone)


def our_zone_of(host):
    return next((z for z in OUR_ZONES if isinstance(host, str) and at_or_under(host, z)), None)


def password_findings(doc):
    """The password rule, for a brand that isn't ours: a password is typed on
    the sign-in edge, so zones.app is under the brand's own domain."""
    _, app = field_value(doc, "zones.app")
    z = our_zone_of(app)
    if not z:
        return []
    return [("zones.app", "password", f"is {z} or a name under it: a password is typed on the sign-in edge, so a brand "
                                      "that isn't ours puts its app zone under its own domain, never k2.dev or k5.dev")]


def one_label_under(host, zone):
    """The label of `host` when it is exactly one label under `zone`."""
    if not isinstance(host, str) or not isinstance(zone, str) or not host.endswith("." + zone):
        return None
    lab = host[: -len(zone) - 1]
    return lab if lab and "." not in lab else None


def own_extras(doc):
    """zones.reserved's entries, when it is a list of strings."""
    _, v = field_value(doc, "zones.reserved")
    return [x for x in v if isinstance(x, str)] if isinstance(v, list) else []


def reserved_findings(doc, ours):
    """(field, rule, why) for zones.reserved: ours hold none (ours); each
    entry is new: never edge, never already reserved (reserved)."""
    present, v = field_value(doc, "zones.reserved")
    if not present or not isinstance(v, list):
        return []
    f = "zones.reserved"
    if ours and v:
        return [(f, "ours", f"lists {len(v)} label(s): our brands hold none (the control plane's list is ours)")]
    for i, x in enumerate(v):
        if not isinstance(x, str):
            continue
        if x in ZONE_OWN_LABELS:
            return [(f, "reserved", f"{f}[{i}] {x!r} is a name the control plane writes in every partner zone "
                                    f"({x}.<zone>, which every server's name points at): go-live stops until another "
                                    "name is picked with the control plane")]
        if label_is_reserved(x):
            return [(f, "reserved", f"{f}[{i}] {x!r} is already reserved (the control plane's list, or its rules: the "
                                    "apex, a leading _, fewer than 3 characters, all digits, turn-): leave it out; the "
                                    "list holds only labels that are new")]
    return []


def zone_findings(doc):
    """(field, rule, why) for a brand that isn't ours: the box zone rules
    (subzone: its boxes under its own domain; its site and mail never its
    sign-in edge's zone nor under it, nor ours, and in its box zone only the
    zone itself or one reserved label under it; its sign-in zone outside the
    box zone or one reserved label under it), its own existing names
    (reserved: a label zones.reserved lists is never the sign-in zone nor a
    host of its nameservers or [control] under the box zone) and any value
    in the file that names k2.dev (k2dev). k5.dev may stay in [control] and
    the nameservers: our shared services."""
    out = []
    _, label = field_value(doc, "zones.label")
    _, app = field_value(doc, "zones.app")
    z = our_zone_of(label)
    if z:
        out.append(("zones.label", "subzone", f"is {z} or a name under it: a brand that isn't ours names its boxes "
                                              "under its own domain, never k2.dev or k5.dev"))
    extras = own_extras(doc)
    hosts = [("zones.app", app)]
    _, ns = field_value(doc, "zones.nameservers")
    hosts += [("zones.nameservers", n) for n in (ns if isinstance(ns, list) else [])]
    _, relay = field_value(doc, "control.relay")
    hosts.append(("control.relay", relay))
    for k in ("connect", "cert", "push", "relay_list", "web_api"):
        _, url = field_value(doc, f"control.{k}")
        if isinstance(url, str) and url.startswith("https://"):
            hosts.append((f"control.{k}", url[len("https://"):].split("/")[0]))
    for field, host in hosts:
        lab = one_label_under(host, label)
        if lab is not None and lab in extras:
            out.append((field, "reserved", f"{host!r} is {lab!r} under zones.label, a label zones.reserved lists as the "
                                           "brand's own existing name: the control plane never serves a name the brand "
                                           "already uses"))
    def own_record(host):
        """Why `host` is a name the control plane writes itself, if it is."""
        lab = one_label_under(host, label)
        if lab in ZONE_OWN_LABELS:
            return (f"{host!r} is {lab!r} under zones.label {label!r}, a name the control plane writes itself "
                    f"({lab}.<zone>, which every server's name points at): never the brand's site, mail or sign-in zone")
        return None

    if isinstance(app, str) and own_record(app):
        out.append(("zones.app", "subzone", own_record(app)))
    elif isinstance(app, str) and isinstance(label, str) and at_or_under(app, label):
        lab = one_label_under(app, label)
        if lab is None or not label_is_reserved(lab, extras):
            out.append(("zones.app", "subzone", f"{app!r} is under zones.label {label!r} but is not one reserved label "
                                                "under it: a server could take that name, and its names would be sign-in "
                                                f"hosts. Put the sign-in zone outside the box zone, or at one reserved "
                                                f"label under it (app.{label})"))
    names = []
    _, site = field_value(doc, "links.site")
    if isinstance(site, str) and site.startswith("https://"):
        names.append(("links.site", "its host", site[len("https://"):].split("/")[0]))
    for field in ("links.support_email", "links.contact_email", "mail.system_from"):
        _, addr = field_value(doc, field)
        # {server} is each box's own name, under the box zone on purpose.
        if isinstance(addr, str) and "@" in addr and addr.rsplit("@", 1)[1] != "{server}":
            names.append((field, "its domain", addr.rsplit("@", 1)[1]))
    for field, what, name in names:
        if isinstance(app, str) and at_or_under(name, app):
            out.append((field, "subzone", f"{what} {name!r} is zones.app {app!r} or a name under it: the brand's site "
                                          "and mail never share a name with its boxes or its sign-in edge, whose zones "
                                          "hold its customers' names"))
        elif own_record(name):
            out.append((field, "subzone", f"{what} {own_record(name)}"))
        elif isinstance(label, str) and name != label and at_or_under(name, label):
            lab = one_label_under(name, label)
            if lab is None:
                out.append((field, "subzone", f"{what} {name!r} is more than one label under zones.label {label!r}, "
                                              "where a server's own names are: the brand's site and mail are the zone "
                                              "itself, one reserved label under it, or outside it"))
            elif not label_is_reserved(lab, extras):
                out.append((field, "subzone", f"{what} {name!r} is {lab!r} under zones.label {label!r}, a label a server "
                                              "could take: the brand's site and mail are the zone itself, one reserved "
                                              f"label under it, or outside it. If the brand already uses {lab!r}, list "
                                              "it in zones.reserved"))
        elif our_zone_of(name):
            out.append((field, "subzone", f"{what} {name!r} is {our_zone_of(name)} or a name under it: a brand that "
                                          "isn't ours has its site and mail under its own domain"))

    def strings(path, v):
        if isinstance(v, str):
            yield path, v
        elif isinstance(v, list):
            for i, x in enumerate(v):
                yield from strings(f"{path}[{i}]", x)
        elif isinstance(v, dict):
            for k, x in v.items():
                yield from strings(f"{path}.{k}" if path else k, x)

    for path, s in strings("", doc):
        if NAMES_K2_DEV.search(s):
            field = ".".join(path.split("[")[0].split(".")[:2])
            out.append((field, "k2dev", f"{path} {s!r} names k2.dev: a brand that isn't ours names k2.dev nowhere in its "
                                        "file (its [control] may be our shared services' k5.dev twins, and its "
                                        "nameservers ours under k5.dev)"))
    return out


def claim_key_findings(doc, ours, default, folder):
    """(field, rule, why) for control.claim_keys, when it is a list of the
    right shape: ours hold none; no kid of ours, none of our dashboard's
    keys and no sign-in edge key (this brand's, the default brand's or one
    of our brands'); no other brand file's edge or claim key."""
    present, keys = field_value(doc, "control.claim_keys")
    if not present or edge_keys_problem(keys, may_be_empty=True):
        return []
    f = "control.claim_keys"
    if ours and keys:
        return [(f, "ours", f"lists {len(keys)} key(s): our brands hold none (our servers' first owner comes from "
                            f"our dashboard's keys). {CLAIM_KEYS_RULE}")]
    has_edge, own_edge = field_value(doc, "zones.edge_keys")
    edge = [("this brand", k) for k in (own_edge if has_edge and isinstance(own_edge, list) else [])]
    edge += our_edge_keys(default)
    for k in keys:
        p = next((p for p in OUR_KID_PREFIXES if k["kid"].startswith(p)), None)
        if p:
            return [(f, "claimkeys", f"holds the kid {k['kid']}, which starts with {p}, a kid of ours: {CLAIM_KEYS_RULE}")]
        if k["pubkey"] in OUR_DASHBOARD_PUBKEYS:
            return [(f, "claimkeys", f"holds {k['kid']}, whose key is our dashboard's: {CLAIM_KEYS_RULE}")]
        for _, (who, o) in same_edge_keys([k], edge):
            return [(f, "claimkeys", f"holds {k['kid']}, which is {who}'s sign-in edge key {o.get('kid')} (by its kid "
                                     f"or its key): the sign-in edge's key never signs a claim. {CLAIM_KEYS_RULE}")]
    top = os.path.join(HERE, "brand")
    theirs = []
    for d in sorted(os.listdir(top)):
        other = os.path.join(top, d)
        if not os.path.isfile(os.path.join(other, "brand.toml")) or os.path.realpath(other) == folder:
            continue
        odoc = read_doc(other)
        for field in ("zones.edge_keys", "control.claim_keys"):
            has, ks = field_value(odoc, field)
            if has and isinstance(ks, list):
                theirs += [(f"brand {d}", k) for k in ks]
    return [(f, "shared", f"holds {who}'s key {o.get('kid')} (by its kid or its key): every brand has its own. "
                          f"{CLAIM_KEYS_RULE}")
            for _, (who, o) in same_edge_keys(keys, theirs)][:1]


def shared_edge_key_findings(doc, folder):
    """Every zone has its own edge key: this brand's are no other brand
    file's in this repo's brand/ (by kid or by key)."""
    present, keys = field_value(doc, "zones.edge_keys")
    if not present:
        return []
    top = os.path.join(HERE, "brand")
    theirs = []
    for d in sorted(os.listdir(top)):
        other = os.path.join(top, d)
        if not os.path.isfile(os.path.join(other, "brand.toml")) or os.path.realpath(other) == folder:
            continue
        has, ks = field_value(read_doc(other), "zones.edge_keys")
        if has:
            theirs += [(f"brand {d}", k) for k in ks or []]
    return [("zones.edge_keys", "shared", f"holds {who}'s edge key {o.get('kid')} (by its kid or its key): every "
                                          f"zone has its own key. {EDGE_KEYS_RULE}")
            for _, (who, o) in same_edge_keys(keys, theirs)]


def template_edge_keys():
    """The distributor template's [zones] edge_keys: (kids, keys)."""
    path = os.path.join(HERE, TEMPLATE_BRAND)
    try:
        with open(path, "rb") as f:
            keys = tomllib.load(f)["zones"]["edge_keys"]
        return {k["kid"] for k in keys}, {k["pubkey"] for k in keys}
    except (OSError, KeyError, TypeError) as e:
        sys.exit(f"brand lint: can't read the template's test-only edge key from {TEMPLATE_BRAND} ({e}): "
                 "the --hosted edge key check did not run")


def field_findings(doc, ours, hosted, default, folder=None):
    """(field, rule, why) for every other field: unknown tables and keys,
    shapes, the machine names, the zones and edge keys, and with `hosted`
    what a hosted box needs. One finding per field: the first rule it
    breaks (a k2.dev value that is also ours is named once, as ours)."""
    out = field_findings_all(doc, ours, hosted, default, folder)
    seen, kept = set(), []
    for f in out:
        if f[0] in seen:
            continue
        seen.add(f[0])
        kept.append(f)
    return kept


def field_findings_all(doc, ours, hosted, default, folder):
    out = []
    for key, value in doc.items():
        if key.startswith("root_helper"):
            out.append((key, "roothelper", ROOT_HELPER_REFUSED))
            continue
        if isinstance(value, dict):
            for k in value:
                if k.startswith("root_helper"):
                    out.append((f"{key}.{k}", "roothelper", ROOT_HELPER_REFUSED))
        if key in ("id", "schema"):
            continue
        if key not in TABLES:
            out.append((key, "unknown", f"a table this build does not know (it knows {', '.join(TABLES)})"))
            continue
        if not isinstance(value, dict):
            out.append((key, "shape", "must be a table"))
            continue
        known = TABLES[key]
        if known is None:
            continue
        for k in value:
            if k not in known and not k.startswith("root_helper"):
                out.append((f"{key}.{k}", "unknown", f"a key [{key}] does not hold (it knows {', '.join(known)})"))
    for field, shape in FIELD_SHAPES.items():
        present, v = field_value(doc, field)
        if not present:
            continue
        why = shape_problem(shape, v, ours)
        if why:
            out.append((field, "shape", f"must be {why}" if not why.startswith(("[", "lists", "must")) else why))
            continue
        if field == "machine.home":
            _, want = field_value(default, field)
            _, own_app = field_value(doc, "package.bundle_id")
            _, our_app = field_value(default, "package.bundle_id")
            prefix = lambda b: b[: -len(".app")] if isinstance(b, str) and b.endswith(".app") else b
            # A bundle id left out is its own finding (required), not this.
            if v != want and own_app is not None and prefix(own_app) == prefix(our_app):
                out.append((field, "machine", f"is its own ({v!r}) but [package] bundle_id makes the default brand's ids: "
                            "two homes would share launchd labels and keychain items"))
    _, takeover = field_value(doc, "install.takeover")
    if takeover is True and not (ours and doc.get("id") == TAKEOVER_BRAND):
        out.append(("install.takeover", "takeover", TAKEOVER_REFUSED))
    elif takeover is True:
        home_set, home = field_value(doc, "machine.home")
        if not home_set:
            _, home = field_value(default, "machine.home")
        if home != TAKEOVER_HOME:
            out.append(("machine.home", "takeover", TAKEOVER_HOME_REFUSED))
    out += icon_findings(doc, folder or os.path.realpath("."))
    out += anon_role_findings(doc)
    out += control_findings(doc, doc.get("id"), ours, default.get("id"), default)
    # The sign-in edge's zone is its own, in every brand.
    _, app = field_value(doc, "zones.app")
    _, label = field_value(doc, "zones.label")
    _, base_app = field_value(default, "zones.app")
    _, base_label = field_value(default, "zones.label")
    app, label = (base_app if app is None else app), (base_label if label is None else label)
    if isinstance(app, str) and app == label:
        out.append(("zones.app", "zones", f"is zones.label ({app!r}): the sign-in edge's zone is a zone of its own, "
                                          "beside the box zone"))
    # An our-brand box zone is one of ours exactly (k2.dev, or k5.dev for
    # brand k5): it is the brand's platform zone (crates/k2-brand
    # check_ours_label, k2-client hosts.rs PLATFORM_ZONE).
    if ours and isinstance(label, str) and label not in OUR_ZONES:
        out.append(("zones.label", "zones", f"{label!r} is not one of our zones: an our-brand box is named under "
                                            "k2.dev or k5.dev, its platform zone"))
    if not ours:
        out += password_findings(doc)
        out += not_ours_findings(doc, default)
        out += account_db_findings(doc, default)
        out += anon_key_findings(doc, default)
        out += zone_findings(doc)
    out += shared_edge_key_findings(doc, folder or os.path.realpath("."))
    out += claim_key_findings(doc, ours, default, folder or os.path.realpath("."))
    out += reserved_findings(doc, ours)
    # A Postal code needs Postal on (crates/k2-brand brand_file_mail.rs).
    _, postal = field_value(doc, "mail.postal")
    _, code = field_value(doc, "mail.postal_code")
    if postal is None:
        _, postal = field_value(default, "mail.postal")
    if isinstance(code, str) and code and postal is False:
        out.append(("mail.postal_code", "postal", f"{code!r} is set while mail.postal is false: a brand whose boxes "
                                                  "don't join Postal has no Postal code (set it to \"\")"))
    if hosted and not ours:
        eids, elines = template_edge_keys()
        for k in (doc.get("zones") or {}).get("edge_keys") or []:
            if isinstance(k, dict) and (k.get("kid") in eids or k.get("pubkey") in elines):
                out.append(("zones.edge_keys", "testkey",
                            f"holds the distributor template's test-only edge key {k.get('kid')}: its private half "
                            "was never kept; put the kid and key you are given for your app zone here"))
        # A partner build never carries the shell CLI. Left
        # out, cli.no_bash is true (k2-brand and brand-values.mjs read it so).
        if (doc.get("cli") or {}).get("no_bash") is False:
            out.append(("cli.no_bash", "shell", NO_BASH_REFUSED))
        ids, lines = test_only_keys()
        for k in (doc.get("update") or {}).get("keys") or []:
            if isinstance(k, dict) and (k.get("key_id") in ids or k.get("pubkey") in lines):
                out.append(("update.keys", "testkey",
                            f"holds the distributor template's test-only key {k.get('key_id')}: "
                            "its private half never existed; put your own update key here"))
        for field in HOSTED:
            if field in SETS_ITS_OWN or field in SETS_ON_PURPOSE:
                continue  # asked of every brand that isn't ours, above
            present, v = field_value(doc, field)
            if not present:
                out.append((field, "hosted", "a hosted box needs it set"))
                continue
            if field in HOSTED_SOME and v == "":
                out.append((field, "hosted", "a hosted box needs a link here, not \"\""))
                continue
            if field in HOSTED_NOT_OURS and v != "":
                _, theirs = field_value(default, field)
                if v == theirs:
                    out.append((field, "ours", "is the default brand's own value; a hosted box sets its own"))
    return out


# ── the live checks ────────────────────────────────────────────────────

def fetch(env, default):
    url = os.environ.get(env) or default
    try:
        with urllib.request.urlopen(url, timeout=120) as r:
            data = r.read()
    except Exception as e:  # any failure: the check did not run
        raise SystemExit(f"brand lint: can't read {url} ({e}): the package check did not run")
    if url.endswith(".gz"):
        data = gzip.decompress(data)
    return data.decode("utf-8", errors="replace")


def host_findings(name):
    out = []
    r = subprocess.run(["bash", "-c", 'command -v -- "$1"; type -a -- "$1"', "bash", name], capture_output=True, text=True)
    if r.stdout.strip():
        out.append(("host", f"bash finds it: {r.stdout.strip().splitlines()[0]}"))
    if shutil.which("zsh"):
        r = subprocess.run(["zsh", "-f", "-c", 'whence -a -- "$1"', "zsh", name], capture_output=True, text=True)
        if r.stdout.strip():
            out.append(("host", f"zsh finds it: {r.stdout.strip().splitlines()[0]}"))
    for shell in ("powershell.exe", "pwsh"):
        if shutil.which(shell):
            r = subprocess.run([shell, "-NoProfile", "-Command", f"Get-Command -All -Name '{name}' -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Name"], capture_output=True, text=True)
            if r.stdout.strip():
                out.append(("host", f"{shell} finds it: {r.stdout.strip().splitlines()[0]}"))
    if shutil.which("where.exe"):
        r = subprocess.run(["where.exe", name], capture_output=True, text=True)
        if r.returncode == 0 and r.stdout.strip():
            out.append(("host", f"where.exe finds it: {r.stdout.strip().splitlines()[0]}"))
    return out


_index = {}


def package_findings(name, ok):
    if "brew" not in _index:
        try:
            formulae = json.loads(fetch("BRAND_LINT_BREW_JSON", BREW_JSON))
        except ValueError as e:
            raise SystemExit(f"brand lint: Homebrew's formula list is not JSON ({e}): the package check did not run")
        if not isinstance(formulae, list) or not formulae:
            raise SystemExit("brand lint: Homebrew's formula list is empty or not a list: the package check did not run")
        names = set()
        for f in formulae:
            if not isinstance(f, dict) or not isinstance(f.get("name"), str):
                raise SystemExit("brand lint: a Homebrew formula with no name: the package check did not run")
            names.add(f["name"])
            for key in ("aliases", "oldnames", "executables"):
                names.update(v for v in (f.get(key) or []) if isinstance(v, str))
        _index["brew"] = names
        names = set()
        for line in fetch("BRAND_LINT_DEBIAN_CONTENTS", DEBIAN_CONTENTS).splitlines():
            path = line.split()[0] if line.split() else ""
            for prefix in ("usr/bin/", "bin/", "usr/sbin/"):
                if path.startswith(prefix) and "/" not in path[len(prefix):]:
                    names.add(path[len(prefix):])
        _index["debian"] = names
    hits = []
    if name in _index["brew"]:
        hits.append("a Homebrew formula, alias or program")
    if name in _index["debian"]:
        hits.append("a Debian package's program")
    if shutil.which("pkgfile"):
        r = subprocess.run(["pkgfile", "-b", name], capture_output=True, text=True)
        if r.stdout.strip():
            hits.append(f"an Arch package's program ({r.stdout.strip().splitlines()[0]})")
    if shutil.which("winget"):
        r = subprocess.run(["winget", "search", "--exact", "--name", name], capture_output=True, text=True)
        if r.returncode == 0 and name in r.stdout:
            hits.append("a winget package")
    if hits and name not in ok:
        return [("package", f"{', '.join(hits)}: needs K2's and the Kessel Steward's sign-off in collision-ok.toml")]
    return []


# ── the commands ───────────────────────────────────────────────────────

ORDER = ("shape", "product", "ours", "hard", "unique", "registry", "text", "soft", "host", "package")


# A kid with this word is a stand-in that fails closed (brand/k5's until the
# relays' keys arrive): a build to ship (--ship) refuses it.
PLACEHOLDER_KID = re.compile(r"placeholder", re.IGNORECASE)


def placeholder_findings(doc):
    """The edge and claim keys whose kid names a placeholder: no build that
    ships may carry one (scripts/brand/k5-build.sh asks with --ship)."""
    out = []
    for field in ("zones.edge_keys", "control.claim_keys"):
        _, keys = field_value(doc, field)
        for k in keys if isinstance(keys, list) else []:
            kid = k.get("kid") if isinstance(k, dict) else None
            if isinstance(kid, str) and PLACEHOLDER_KID.search(kid):
                out.append((field, "placeholder", f"holds the placeholder kid {kid!r}: a build to ship carries the real "
                                                  "keys (a rehearsal build says so: K5_REHEARSAL=1)"))
    return out


def lint_brand(folder, live, registry=None, hosted=False, ship=False):
    brand = read_brand(folder)
    others = [b for b in held() if b["folder"] != brand["folder"]]
    hard, soft = reserved()
    ok = signoffs(folder)
    findings = []
    names = [("id", brand["id"]), ("command", brand["name"])] + [("alias", a) for a in brand["aliases"]]
    if is_ours(brand):
        for what, name in names:
            if not (OUR_ID_SHAPE if what == "id" else SHAPE).fullmatch(name):
                findings.append((what, name, "shape", "must match ^[a-z][a-z0-9]{1,11}$"))
    else:
        for what, name in names:
            for rule, why in name_findings(name, what, others, hard, soft, ok):
                if what == "id" and rule in ("text", "soft"):
                    continue  # an id is never typed or printed as a word
                findings.append((what, name, rule, why))
        for rule, why in product_findings(brand["product"], others):
            findings.append(("product", brand["product"], rule, why))
        if registry is not None:
            findings += registry_findings(names, brand["product"], brand["id"], registry)
        if live:
            for what, name in names[1:]:
                for rule, why in host_findings(name) + package_findings(name, ok):
                    findings.append((what, name, rule, why))
    default = read_doc(os.path.join(HERE, "brand", "k2"))
    for field, rule, why in field_findings(read_doc(folder), is_ours(brand), hosted, default, brand["folder"]):
        findings.append(("field", field, rule, why))
    if ship:
        for field, rule, why in placeholder_findings(read_doc(folder)):
            findings.append(("field", field, rule, why))
    for what, name, rule, why in findings:
        print(f"brand lint: {brand['id']}: {what} {name}: {rule}: {why}", file=sys.stderr)
    if findings:
        print(f"brand lint: {brand['id']}: REFUSED ({len(findings)} finding(s))", file=sys.stderr)
        return 1
    live_note = ", the host and the package indexes" if live and not is_ours(brand) else ""
    if registry is not None and not is_ours(brand):
        live_note += f", the registry ({len(registry)} brands)"
    if hosted and not is_ours(brand):
        live_note += ", the hosted fields"
    if ship:
        live_note += ", no placeholder key"
    print(f"brand lint: {brand['id']}: command {brand['name']}, product {brand['product']!r}: ok (the written lists{live_note})")
    return 0


def lint_name(name, product, registry=None):
    hard, soft = reserved()
    others = held()
    found = name_findings(name, "command", others, hard, soft, {})
    if product is not None:
        found += product_findings(product, others)
    if registry is not None:
        found += [(rule, why) for _, _, rule, why in registry_findings([("command", name)], product, None, registry)]
    rules = sorted({r for r, _ in found}, key=ORDER.index)
    answer = rules[0] if rules else "ok"
    print(f"{name}\t{answer}")
    for rule, why in found:
        print(f"  {rule}: {why}", file=sys.stderr)
    return 1 if rules else 0


def main(argv):
    usage = ("usage: brand.sh lint <brand folder> [--live] [--hosted] [--ship] [--registry <file>]"
             " | brand.sh lint --name <command> [--product <name>] [--registry <file>]")
    args = list(argv)
    registry = None
    if "--registry" in args:
        i = args.index("--registry")
        if i + 1 >= len(args) or args[i + 1].startswith("-") or args.count("--registry") != 1:
            print(usage, file=sys.stderr)
            return 2
        registry = read_registry(args[i + 1])
        del args[i:i + 2]
    hosted = "--hosted" in args
    if hosted:
        if args.count("--hosted") != 1 or args[:1] == ["--name"]:
            print(usage, file=sys.stderr)
            return 2
        args.remove("--hosted")
    ship = "--ship" in args
    if ship:
        if args.count("--ship") != 1 or args[:1] == ["--name"]:
            print(usage, file=sys.stderr)
            return 2
        args.remove("--ship")
    if args[:1] == ["--name"] and len(args) in (2, 4) and (len(args) == 2 or args[2] == "--product"):
        return lint_name(args[1], args[3] if len(args) == 4 else None, registry)
    if len(args) in (1, 2) and not args[0].startswith("-") and args[1:] in ([], ["--live"]):
        if not os.path.isfile(os.path.join(args[0], "brand.toml")):
            print(f"brand lint: no brand.toml in {args[0]}", file=sys.stderr)
            return 2
        return lint_brand(args[0], live=args[1:] == ["--live"], registry=registry, hosted=hosted, ship=ship)
    print(usage, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
