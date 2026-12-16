#!/usr/bin/env python3
"""The brand slots in the CLI's printed text (rebrand B7).

A cli/text page or a cli/src/schema entry names the company, the
sign-in service, the contact address and the source repo by a slot, never
by name:

  {company}        names.company, who makes it (Alakazam Labs in ours)
  {login}          names.login, the account people sign in with (K2 Connect in ours)
  {contact_email}  links.contact_email, where people write when a server
                   can't send feedback (hello@alakazamlabs.com in ours)
  {repo}           links.repo, the public source repo's page
                   (https://github.com/Alakazam-211/K2 in ours)
  {downloads}      feeds.downloads, where a release's files are
                   (<this>/v<version>/<file>: the root helper's installer;
                   https://github.com/Alakazam-211/K2/releases/download in
                   ours, https://dl.k5.dev/k5/releases/download in brand k5)
  {k5_cli_help}, {k5_cli_sentence}
                   the k5 program's switch, as `help advanced` and the
                   `cli status` schema entry say it: a Beta, off by default
                   in Early features (brand k2), or the default with the
                   shell script's way back (brand k5: the brand id k5 with a
                   shell CLI, cli.no_bash false; k2_brand::bridge::
                   K5_CLI_DEFAULT). The same words as crates/k2-brand/src/
                   brand_text.rs K5_CLI_*_WORDS. bash is filled with the
                   Beta words (ours); a brand's copy of the shell swaps them
                   for its own (k5_words, build-cli.sh --brand).

Each build fills them before the text reaches anyone: the k5 binary in
crates/k5-cli/build.rs (brand_text::fill, with this build's brand), the
bash CLI in scripts/build-cli.sh (with ours, brand/k2: bash is built in
the default brand only). The tests that compare a page with what a CLI
prints fill the page first, with this file, so cli/k2 and the default
binary print the very bytes they printed before the slots.

    python3 scripts/brand/page_slots.py < page > filled    fill with ours (brand/k2)
    python3 scripts/brand/page_slots.py --brand DIR < page > filled

The brand file's [names], [links] and [feeds] tables are read with a small reader
of its own (`key = "value"` lines), not tomllib, so this runs on any
Python 3: build-cli.sh runs it on every machine that builds cli/k2.
"""
import json
import os
import re
import sys

HERE = os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
OURS = os.path.join(HERE, "brand", "k2")
# Each slot, and the table and key whose value fills it. A value is named
# by its key (`names()["contact_email"]`): the keys are unique across the
# tables.
SLOTS = (
    ("{company}", "names", "company"),
    ("{login}", "names", "login"),
    ("{contact_email}", "links", "contact_email"),
    ("{repo}", "links", "repo"),
    ("{downloads}", "feeds", "downloads"),
)
# The k5 slots and their words: [Beta (off by default), the default].
# {k5_cli_help} follows "The native `k2` program" in help advanced: the
# rest of that line and the line under it (48 spaces in, the column).
K5_SLOTS = ("{k5_cli_help}", "{k5_cli_sentence}")
_COLUMN = "\n" + " " * 48
K5_WORDS = {
    False: (
        " (Beta): what it answers itself"
        + _COLUMN
        + "Off by default (Settings → General → Advanced → Early features); not on Windows yet",
        "The binary is in Beta: off by default; the owner turns it on in Settings → General → Advanced → Early features. Not on Windows yet.",
    ),
    True: (
        ": what it answers itself"
        + _COLUMN
        + "The default on macOS and Linux; the old shell script: Settings → General → Advanced → “Use the old k2 shell script”",
        "The binary is how the commands work on macOS and Linux; an owner who still needs the shell script turns on “Use the old k2 shell script” in Settings → General → Advanced. Not on Windows yet.",
    ),
}
# The brand that makes the k5 program the default (k2_brand::bridge::RECEIVE_BRAND).
K5_DEFAULT_BRAND = "k5"
_TOP_ID = re.compile(r'^\s*id\s*=\s*"([^"]*)"\s*(?:#.*)?$')
_NO_BASH = re.compile(r'^\s*no_bash\s*=\s*(true|false)\s*(?:#.*)?$')
_TABLE = re.compile(r"^\s*\[([^\]]*)\]\s*(?:#.*)?$")
_KEY = re.compile(r'^\s*([A-Za-z_][A-Za-z0-9_-]*)\s*=\s*("(?:[^"\\]|\\.)*")\s*(?:#.*)?$')


def _tables(brand_dir):
    """{(table, key): value} of the brand file's `key = "value"` lines in
    the tables the slots read."""
    path = os.path.join(brand_dir, "brand.toml")
    wanted = {table for _, table, _ in SLOTS}
    out, table = {}, None
    with open(path, encoding="utf-8") as f:
        for line in f:
            t = _TABLE.match(line)
            if t:
                table = t.group(1).strip()
                continue
            m = _KEY.match(line) if table in wanted else None
            if m:
                out[(table, m.group(1))] = json.loads(m.group(2))
    return out


def k5_cli_default(brand_dir=OURS):
    """Whether the brand makes the k5 program the default: its top-level
    `id` is k5 and its `[cli] no_bash` is false (left out it is true)."""
    brand_id, no_bash, table = None, True, None
    with open(os.path.join(brand_dir, "brand.toml"), encoding="utf-8") as f:
        for line in f:
            t = _TABLE.match(line)
            if t:
                table = t.group(1).strip()
                continue
            if table is None and _TOP_ID.match(line):
                brand_id = _TOP_ID.match(line).group(1)
            elif table == "cli" and _NO_BASH.match(line):
                no_bash = _NO_BASH.match(line).group(1) == "true"
    if brand_id is None:
        sys.exit(f"page_slots: {brand_dir}/brand.toml has no id")
    return brand_id == K5_DEFAULT_BRAND and not no_bash


def names(brand_dir=OURS):
    """{key: value} for each slot's key: the brand's, or the default
    brand's where the brand file leaves the key out."""
    ours, theirs = _tables(OURS), _tables(brand_dir)
    out = {}
    for _, table, key in SLOTS:
        value = theirs.get((table, key), ours.get((table, key)))
        if not value:
            sys.exit(f"page_slots: {OURS}/brand.toml has no [{table}] {key}")
        out[key] = value
    out["k5_cli_default"] = k5_cli_default(brand_dir)
    return out


def fill(text, values=None):
    """`text` with every slot filled (ours when `values` is None)."""
    values = values or names()
    for slot, _, key in SLOTS:
        text = text.replace(slot, values[key])
    for slot, words in zip(K5_SLOTS, K5_WORDS[values["k5_cli_default"]]):
        text = text.replace(slot, words)
    return text


def k5_words(text, default):
    """`text` (bash's join, filled with the Beta words) with the k5
    program's switch said as a brand whose default it is (`default`) says
    it; the text itself otherwise."""
    if not default:
        return text
    for beta, own in zip(K5_WORDS[False], K5_WORDS[True]):
        text = text.replace(beta, own)
    return text


def raw_slots(text):
    """The slots `text` still holds."""
    return [slot for slot, _, _ in SLOTS if slot in text] + [slot for slot in K5_SLOTS if slot in text]


def main(argv):
    brand_dir = OURS
    if argv[:1] == ["--brand"] and len(argv) == 2:
        brand_dir = argv[1]
    elif argv:
        sys.exit("usage: page_slots.py [--brand DIR] < text > filled")
    text = sys.stdin.buffer.read().decode("utf-8")
    sys.stdout.buffer.write(fill(text, names(brand_dir)).encode("utf-8"))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
