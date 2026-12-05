#!/usr/bin/env python3
"""The shell CLI's words in a brand other than k2 (rebrand 0.47.0).

cli/k2 says `K2` for the product and `k2` for the command, everywhere a
person reads it: help pages, usage lines, errors, its Python's prints. A
brand other than k2 ships a copy whose words are its own: `K2` the
brand's product (names.product), `k2` its command (cli.name). This is the
rule for that copy, line by line, run after the k5-bridge stand-in goes
in. Its twins are k2_brand::bridge::shell_words (the copies the k5
program and the daemon embed) and scripts/build-cli.sh --brand (which
imports this file); scripts/brand/check-no-bash.py imports it too, to know
the copy. The tests hold the copies to the same bytes.

A word is `K2` or `k2` standing alone: no letter, digit, `_`, `-`, `/`,
`~` or `$` before it, no letter, digit, `_`, `-`, `/` or `~` after it, and
`.` after it only where no letter or digit follows (`to K2.`, not
`k2.dev`). An escape before it (`\\n`, `\\t`) is not part of it. So names a
program reads keep their spelling: `K2_TOKEN`, `X-K2-Brand`, `~/.k2`,
`.k2/`, `k2-daemon`, `K2SO`, `$k2`, and every host (`k2.dev`,
`acme.k2.dev`): hosts are left alone.

A word is kept as it is where it is a value or code, not text:
  - an alternative: `|` just before or after it (`k2|standalone`, a case
    label's `off|custom|manager|k2)`);
  - code: `[` or `(` just after it (`K2[A-Z0-9_]*`, `^K2(SO)?_`);
  - a case label of its own (`    k2)`);
  - `k2` as a value or a name: `=` just before it (`RuntimeDirectory=k2`,
    `scope=k2`) or after it (`k2="$1/.k2"`), ` = `, ` == `, ` != ` or
    ` !== ` after it (`const k2 = fromEnv()`), the whole of a quoted
    string (`"k2"`, `'k2'`: the agent mode, the daemon's FROM default, a
    JSON key), or a name with a `:` and more after it (`k2:principal:<id>`,
    `k2:owner`);
  - a table's value column (`k2` and two spaces or more), or one of
    VALUE_PHRASES, where text names the value `k2` (`valid: off,
    custom, manager, k2`);
  - on a line that names K5 (`K5` or `k5` standing alone), a `K2` (with
    `K5`) or a `k2` (with `k5`): the line speaks of the move from K2 to K5
    (`K2 is on this computer and K5 isn't set up yet`);
  - the credits: K2 as the upstream (`<product> is built on K2`, the
    licence line every study page ends with, as brand_text::rename_prose
    writes it, and brand_text::CREDITS).
The shell's own names take the brand's: `_K2_CLI_NAME=k2` (its command,
for lines built in code) is the one `=k2` that changes, and the quoted
`"k2"` of NAME_PHRASES (the --schema manifest's "tool") the ones that do.

    python3 scripts/brand/shell_words.py --names PRODUCT CLI < cli > copy
    python3 scripts/brand/shell_words.py --brand DIR < cli > copy
"""
import json
import os
import re
import sys

# Characters that make a `K2`/`k2` part of a longer name.
_BEFORE = set("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-./~$")
_AFTER = set("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-/~")
# The licence line's source form and the credits (brand_text::LICENCE and
# brand_text::CREDITS): K2 as the upstream stays K2.
LICENCE = "K2 is MIT-licensed open source"
CREDITS = ("K2's patched wry", "K2's public", "It is in K2's")
# Words with a hyphen that, just before K2, read as prose (`non-K2`).
PROSE_HYPHENS = ("non-", "Non-", "pre-")
# Stands in for a credited K2 while the words change (never in cli/k2).
_HELD = "\ue000"
# Where text names the value `k2` (a mode, a variant, a username, a
# default): the text just before it and just after it. The `k2` stays.
VALUE_PHRASES = (
    ("manager, ", ")"),
    ("manager, ", "\""),
    ("manager, ", "'"),
    ("manager | ", ")"),
    ("manager | ", " ("),
    ("Default ", "; standalone"),
    ("identity: ", "\""),
    ("", ": K2 applies it"),
    ("(", " = K2 logins"),
    ("system, ", ", and anyone"),
    ("for t in ", ":"),
    ("(default ", ")"),
    ("user ", " runs it"),
    ("on ", " boxes"),
    ("identity ", " (else"),
    ("(", " |"),
    ("auto   ", " once"),
    ("is ", " or standalone"),
    ("", " object"),
    ("", " for a drain"),
    ("host \u2014 ", ""),
    ("a ", " noun"),
)
# Where the shell names itself with a quoted `k2` (the --schema manifest's
# "tool"): the text just before it and just after it. That `k2` takes the
# brand's command, as `_K2_CLI_NAME=k2` does.
NAME_PHRASES = (
    ("\"tool\": \"", "\""),
)
# Sew's names that start with K5 (the box's own voice rooms): a line
# with one of them alone doesn't speak of the move.
_SPACE = re.compile(r"K5 (?:Space|rooms|ROOMS)")
# The shell's own command name, for lines it builds in code.
_CLI_NAME_LINE = "_K2_CLI_NAME=k2"


def _standalone(line, s, e):
    b = line[s - 1] if s > 0 else ""
    if b and b in _BEFORE:
        # `\n` and `\t` escapes end a word as a newline or a tab would, and
        # a prose hyphen (`non-K2`, `pre-K2`) joins no name.
        escape = b in "nt" and s >= 2 and line[s - 2] == "\\"
        hyphen = any(
            line[:s].endswith(w) and not (s > len(w) and (line[s - len(w) - 1].isalnum() or line[s - len(w) - 1] == "_"))
            for w in PROSE_HYPHENS
        )
        if not (escape or hyphen):
            return False
    a = line[e] if e < len(line) else ""
    if a == ".":
        return not (e + 1 < len(line) and line[e + 1].isalnum())
    return not (a and a in _AFTER)


def _names(line, word):
    """Whether `word` stands alone somewhere in `line`."""
    i = 0
    while True:
        s = line.find(word, i)
        if s < 0:
            return False
        if _standalone(line, s, s + len(word)):
            return True
        i = s + 1


def _kept(line, s, word):
    """Whether the standalone word at line[s:s+2] stays as it is."""
    e = s + 2
    b = line[s - 1] if s > 0 else ""
    a = line[e] if e < len(line) else ""
    a2 = line[e + 1] if e + 1 < len(line) else ""
    if a == "|" or (b == "|" and a != " ") or a in ("[", "("):
        return True
    if word == "k2":
        if any(line[:s].endswith(x) and line.startswith(y, e) for x, y in NAME_PHRASES):
            return False
        if a == ")" and not line[:s].strip():
            return True
        if b == "=" or a == "=":
            return True
        # A table's value column: two spaces or more after it.
        if line.startswith("  ", e):
            return True
        if any(line.startswith(op, e) for op in (" = ", " == ", " != ", " !== ")):
            return True
        if b in ("\"", "'") and a == b:
            return True
        if a == ":" and a2 and not a2.isspace() and a2 not in "\"'":
            return True
        if any(line[:s].endswith(x) and line.startswith(y, e) for x, y in VALUE_PHRASES):
            return True
    return False


def words_line(line, product, cli):
    """One line in the brand's words."""
    if line == _CLI_NAME_LINE:
        return "_K2_CLI_NAME=" + cli
    if "K2" not in line and "k2" not in line:
        return line
    keep_product = _names(_SPACE.sub("", line), "K5")
    keep_cli = _names(line, "k5")
    line = line.replace(LICENCE, product + " is built on " + _HELD + ", which is MIT-licensed open source")
    for c in CREDITS:
        line = line.replace(c, c.replace("K2", _HELD))
    out, last, i = [], 0, 0
    while True:
        s = min((x for x in (line.find("K2", i), line.find("k2", i)) if x >= 0), default=-1)
        if s < 0:
            break
        word = line[s:s + 2]
        i = s + 1
        if not _standalone(line, s, s + 2) or _kept(line, s, word):
            continue
        if (word == "K2" and keep_product) or (word == "k2" and keep_cli):
            continue
        out.append(line[last:s])
        out.append(product if word == "K2" else cli)
        last = s + 2
        i = last
    out.append(line[last:])
    return "".join(out).replace(_HELD, "K2")


def shell_words(text, product, cli):
    """`text` (cli/k2, or a part of it) in the brand's words, line by line.
    The default brand's names (K2, k2) give the text itself."""
    if product == "K2" and cli == "k2":
        return text
    return "\n".join(words_line(l, product, cli) for l in text.split("\n"))


_TABLE = re.compile(r"^\s*\[([^\]]*)\]\s*(?:#.*)?$")
_KEY = re.compile(r'^\s*([A-Za-z_][A-Za-z0-9_-]*)\s*=\s*("(?:[^"\\]|\\.)*")\s*(?:#.*)?$')


def brand_names(brand_dir):
    """(names.product, cli.name) from the brand file in `brand_dir`."""
    found, table = {}, None
    with open(os.path.join(brand_dir, "brand.toml"), encoding="utf-8") as f:
        for line in f:
            t = _TABLE.match(line)
            if t:
                table = t.group(1).strip()
                continue
            m = _KEY.match(line)
            if m and (table, m.group(1)) in (("names", "product"), ("cli", "name")):
                found[(table, m.group(1))] = json.loads(m.group(2))
    product, cli = found.get(("names", "product")), found.get(("cli", "name"))
    if not product or not cli:
        sys.exit(f"shell_words: {brand_dir}/brand.toml has no [names] product or [cli] name")
    return product, cli


def main(argv):
    if argv[:1] == ["--names"] and len(argv) == 3:
        product, cli = argv[1], argv[2]
    elif argv[:1] == ["--brand"] and len(argv) == 2:
        product, cli = brand_names(argv[1])
    else:
        sys.exit("usage: shell_words.py --names PRODUCT CLI | --brand DIR  < text > text")
    text = sys.stdin.buffer.read().decode("utf-8")
    sys.stdout.buffer.write(shell_words(text, product, cli).encode("utf-8"))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
