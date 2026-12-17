#!/usr/bin/env python3
"""The git tree id (sha1) of a folder's files, the way `git rev-parse
HEAD:<dir>` names it for a clean checkout, without git.

    python3 -I scripts/lib/git-tree-hash.py <dir>

For a build job whose checkout has no usable git (scripts/ci/brand-env.sh
falls back to it): the brand folder a release names is bound by this id
(BUILD_BRAND_TREE), which the signing user reads from GitHub at the tag.
Regular files are 100644 (100755 when executable), links 120000 (their
target), folders 40000; empty folders are not in git and are left out, as
is <dir>'s own .git (a checkout's link to its repository). A .git further
down counts like any other name.
Exit 0 and the id on stdout; 1 (and why) when the folder can't be read.
"""
import hashlib
import os
import stat
import sys


def obj(kind, data):
    return hashlib.sha1(b"%s %d\0" % (kind, len(data)) + data).digest()


def tree(path, top=False):
    """The raw sha1 of path's tree object, or None for a folder git keeps nothing of."""
    entries = []
    for name in os.listdir(path):
        if top and name == ".git":
            continue
        p = os.path.join(path, name)
        st = os.lstat(p)
        if stat.S_ISLNK(st.st_mode):
            entries.append((name.encode(), b"120000", obj(b"blob", os.readlink(p).encode())))
        elif stat.S_ISDIR(st.st_mode):
            sub = tree(p)
            if sub is not None:
                entries.append((name.encode() + b"/", b"40000", sub))
        elif stat.S_ISREG(st.st_mode):
            mode = b"100755" if st.st_mode & stat.S_IXUSR else b"100644"
            with open(p, "rb") as f:
                entries.append((name.encode(), mode, obj(b"blob", f.read())))
    if not entries:
        return None
    # git sorts a folder's entries by name, a subfolder's name as if it ended in "/".
    entries.sort(key=lambda e: e[0])
    body = b"".join(mode + b" " + name.rstrip(b"/") + b"\0" + sha for name, mode, sha in entries)
    return obj(b"tree", body)


def main(argv):
    if len(argv) != 1:
        print("usage: git-tree-hash.py <dir>", file=sys.stderr)
        return 2
    if not os.path.isdir(argv[0]):
        print("git-tree-hash: %s is not a folder" % argv[0], file=sys.stderr)
        return 1
    t = tree(argv[0], top=True)
    if t is None:
        print("git-tree-hash: %s holds no files" % argv[0], file=sys.stderr)
        return 1
    print(t.hex())
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
