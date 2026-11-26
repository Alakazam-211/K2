#!/usr/bin/env python3
"""Make the salted form of a private name list, for scripts/private-names-gate.py.

    python3 scripts/garden/private-names-salt.py make <plain list> <out file>

Reads a plain list (one name per line, `#` for comments) and writes <out
file>: a header `# k2 private names: sha256, salt <hex>` with a fresh
random salt, then one line per name, sha256 of the salt's hex then the
lowercased name, in a shuffled order. The file is created new with mode
0600 (an existing one is refused), and never inside this repo: the
salted copy is for a machine that must not hold the names themselves.
"""
import hashlib
import os
import random
import secrets
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.normpath(os.path.join(HERE, "..", ".."))


def load_gate():
    import importlib.util
    spec = importlib.util.spec_from_file_location("private_names_gate", os.path.join(ROOT, "scripts", "private-names-gate.py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def main(argv):
    if len(argv) != 3 or argv[0] != "make":
        sys.exit("usage: private-names-salt.py make <plain list> <out file>")
    src, out = argv[1], argv[2]
    gate = load_gate()
    (form, _), names = gate.read_list(src)
    if form != "plain":
        sys.exit(f"private-names-salt: {src} is already a salted list")
    if not names:
        sys.exit(f"private-names-salt: {src} holds no names")
    full = os.path.realpath(out)
    if full == ROOT or full.startswith(ROOT + os.sep):
        sys.exit(f"private-names-salt: {out} is inside the repo; write it outside the tree")
    salt = secrets.token_hex(32)
    hashes = [gate.salted(salt, n) for n in names]
    random.SystemRandom().shuffle(hashes)
    fd = os.open(out, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(fd, "w", encoding="utf-8") as f:
        f.write(f"# k2 private names: sha256, salt {salt}\n")
        f.write("".join(h + "\n" for h in hashes))
    print(f"private-names-salt: wrote {len(hashes)} hashes to {out} (mode 0600)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
