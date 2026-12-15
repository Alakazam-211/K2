#!/usr/bin/env python3
"""release-profile-gate.py: keep workspace Fat LTO out of CI and test scripts.

Workspace [profile.release] in Cargo.toml enables Fat LTO (lto = true,
codegen-units = 16, strip = true). Shipped release builders need that; CI
checks and test harnesses should compile with the default dev/test profile
unless a specific test requires a release build (for example, checking the
stripped release binary's size cap or measuring runtime throughput).

Scope (walked directly on disk, no git calls so compute nodes work):
  - .github/workflows/checks.yml
  - scripts/ci/   (excluding shipped release builders build-linux-bins.sh
                   and build-linux-app.sh, and this gate itself)
  - scripts/test/
  - tests/linux/
  - tests/cli/

Standalone codec/media benchmark scripts under crates/ are outside this
scope because speed is what they measure.

Rule:
  Every active (non-comment) cargo invocation using --release,
  --profile release, --profile=release, --cargo-profile release, or
  --cargo-profile=release must either:
    1. have a `# release-why: <reason>` comment on the same line or in
       the immediately preceding comment block, or
    2. belong to ALLOWLISTED_FILES below (untouched measurement scripts).

Usage:
  python3 -B scripts/ci/release-profile-gate.py [--root DIR]
"""

from __future__ import annotations

import argparse
import os
import re
import sys
from pathlib import Path

EXCLUDED_FILES: set[str] = {
    "scripts/ci/build-linux-bins.sh",
    "scripts/ci/build-linux-app.sh",
    "scripts/ci/release-profile-gate.py",
}

# Untouched measurement scripts where release speed is what is measured.
ALLOWLISTED_FILES: dict[str, str] = {
    "scripts/test/deskd-checks.sh": (
        "live video encode and remote desktop throughput harness "
        "(speed is what it measures)"
    ),
}

SCAN_FILES: tuple[str, ...] = (".github/workflows/checks.yml",)
SCAN_DIRS: tuple[str, ...] = (
    "scripts/ci",
    "scripts/test",
    "tests/linux",
    "tests/cli",
)

WHY_RE = re.compile(r"#\s*release-why:\s*\S+")
YAML_RUN_RE = re.compile(r"^(\s*)(?:-\s+)?run:\s*(.*)$")
YAML_BLOCK_SCALAR_RE = re.compile(r"^[|>][+-]?\d*(?:\s+#.*)?$")
FUNC_DEF_RE = re.compile(
    r"^\s*(?:function\s+([A-Za-z_][A-Za-z0-9_-]*)\s*(?:\(\s*\))?|([A-Za-z_][A-Za-z0-9_-]*)\s*\(\s*\))\s*\{?"
)
SHELL_NAMES = {"sh", "bash", "dash", "zsh"}
SHORT_C_FLAG_RE = re.compile(r"^-[A-Za-z]*c$")


def is_binary_bytes(sample: bytes) -> bool:
    return b"\x00" in sample


def collect_target_files(root: Path) -> list[tuple[str, Path]]:
    found: dict[str, Path] = {}
    for rel in SCAN_FILES:
        p = root / rel
        if p.is_file():
            found[rel] = p
    for rel_dir in SCAN_DIRS:
        base = root / rel_dir
        if not base.is_dir():
            continue
        for dirpath, dirnames, filenames in os.walk(base):
            dirnames[:] = sorted(
                d for d in dirnames if d not in ("__pycache__", ".git", "node_modules", "target")
            )
            for fname in sorted(filenames):
                if fname.endswith(".pyc"):
                    continue
                full = Path(dirpath) / fname
                if not full.is_file():
                    continue
                rel = full.relative_to(root).as_posix()
                if rel in EXCLUDED_FILES:
                    continue
                found[rel] = full
    return sorted(found.items(), key=lambda kv: kv[0])


def split_code_and_comment(line: str) -> tuple[str, str]:
    """Split a shell line into (code, comment) respecting quotes and escapes."""
    in_sq = False
    in_dq = False
    i = 0
    n = len(line)
    while i < n:
        c = line[i]
        if in_sq:
            if c == "'":
                in_sq = False
            i += 1
        elif in_dq:
            if c == "\\" and i + 1 < n:
                i += 2
                continue
            if c == '"':
                in_dq = False
            i += 1
        else:
            if c == "\\" and i + 1 < n:
                i += 2
                continue
            if c == "'":
                in_sq = True
                i += 1
            elif c == '"':
                in_dq = True
                i += 1
            elif c == "#" and (i == 0 or line[i - 1].isspace()):
                return line[:i], line[i:]
            else:
                i += 1
    return line, ""


def has_trailing_continuation(code: str) -> bool:
    """True when code ends with an unescaped backslash outside quotes."""
    stripped = code.rstrip("\r\n")
    if not stripped.endswith("\\"):
        return False
    in_sq = False
    in_dq = False
    i = 0
    n = len(stripped)
    while i < n:
        c = stripped[i]
        if in_sq:
            if c == "'":
                in_sq = False
            i += 1
        elif in_dq:
            if c == "\\" and i + 1 < n:
                if i + 1 == n - 1:
                    return False
                i += 2
                continue
            if c == '"':
                in_dq = False
            i += 1
        else:
            if c == "\\":
                if i == n - 1:
                    return True
                i += 2
                continue
            if c == "'":
                in_sq = True
            elif c == '"':
                in_dq = True
            i += 1
    return False


def strip_yaml_scalar_quotes(text: str) -> str:
    """Unwrap an inline YAML quoted scalar on a single-line run: value."""
    s = text.strip()
    if len(s) >= 2 and s[0] == "'" and s[-1] == "'":
        return s[1:-1].replace("''", "'")
    if len(s) >= 2 and s[0] == '"' and s[-1] == '"':
        return s[1:-1].replace('\\"', '"').replace("\\\\", "\\")
    return s


def extract_yaml_run_lines(raw_lines: list[str]) -> list[tuple[int, str]]:
    """Extract (1-based lineno, shell_line) entries from YAML run: steps."""
    out: list[tuple[int, str]] = []
    i = 0
    n = len(raw_lines)
    while i < n:
        m = YAML_RUN_RE.match(raw_lines[i])
        if not m:
            i += 1
            continue
        indent = len(m.group(1))
        rest = m.group(2).strip()
        if rest and not YAML_BLOCK_SCALAR_RE.match(rest):
            out.append((i + 1, strip_yaml_scalar_quotes(rest)))
            i += 1
            continue
        i += 1
        while i < n:
            ln = raw_lines[i]
            if not ln.strip():
                i += 1
                continue
            cur_indent = len(ln) - len(ln.lstrip(" "))
            if cur_indent <= indent:
                break
            out.append((i + 1, ln.lstrip(" ")))
            i += 1
    return out


def join_continuations(
    numbered_lines: list[tuple[int, str]],
) -> list[tuple[int, int, str, list[str]]]:
    """Join backslash-continued shell lines, preserving start/end line numbers."""
    out: list[tuple[int, int, str, list[str]]] = []
    buf_code: list[str] = []
    buf_comments: list[str] = []
    start_ln: int | None = None
    end_ln = 0

    for lineno, raw in numbered_lines:
        code, comment = split_code_and_comment(raw)
        if start_ln is None:
            if not code.strip():
                continue
            start_ln = lineno
        end_ln = lineno
        if comment:
            buf_comments.append(comment)
        if not comment and has_trailing_continuation(code):
            buf_code.append(code.rstrip()[:-1] + " ")
            continue
        buf_code.append(code)
        joined = "".join(buf_code).strip()
        if joined:
            out.append((start_ln, end_ln, joined, buf_comments))
        buf_code = []
        buf_comments = []
        start_ln = None

    if start_ln is not None:
        joined = "".join(buf_code).strip()
        if joined:
            out.append((start_ln, end_ln, joined, buf_comments))
    return out


def split_simple_commands(code: str) -> list[list[tuple[str, bool]]]:
    """Split shell code into simple commands of (token, had_quotes) tuples."""
    commands: list[list[tuple[str, bool]]] = []
    cur_cmd: list[tuple[str, bool]] = []
    cur_tok: list[str] = []
    tok_quoted = False
    in_sq = False
    in_dq = False
    i = 0
    n = len(code)

    def flush_tok() -> None:
        nonlocal cur_tok, tok_quoted
        if cur_tok or tok_quoted:
            cur_cmd.append(("".join(cur_tok), tok_quoted))
            cur_tok = []
            tok_quoted = False

    def flush_cmd() -> None:
        nonlocal cur_cmd
        flush_tok()
        if cur_cmd:
            commands.append(cur_cmd)
            cur_cmd = []

    while i < n:
        c = code[i]
        if in_sq:
            if c == "'":
                in_sq = False
            else:
                cur_tok.append(c)
            i += 1
        elif in_dq:
            if c == "\\" and i + 1 < n and code[i + 1] in ('"', "\\", "$", "`"):
                cur_tok.append(code[i + 1])
                i += 2
            elif c == '"':
                in_dq = False
                i += 1
            else:
                cur_tok.append(c)
                i += 1
        else:
            if c == "\\" and i + 1 < n:
                cur_tok.append(code[i + 1])
                i += 2
            elif c == "'":
                in_sq = True
                tok_quoted = True
                i += 1
            elif c == '"':
                in_dq = True
                tok_quoted = True
                i += 1
            elif c in " \t\r\n":
                flush_tok()
                i += 1
            elif c in ";|&()":
                flush_cmd()
                i += 1
                if i < n and code[i] in "|&;":
                    i += 1
            else:
                cur_tok.append(c)
                i += 1

    flush_cmd()
    return commands


def find_cargo_wrappers(raw_lines: list[str]) -> set[str]:
    """Find shell functions in the file whose body forwards args to cargo."""
    wrappers: set[str] = set()
    cur_fn: str | None = None
    brace_depth = 0
    for raw in raw_lines:
        code, _ = split_code_and_comment(raw)
        if cur_fn is None:
            m = FUNC_DEF_RE.match(code)
            if m:
                cur_fn = m.group(1) or m.group(2)
                brace_depth = code.count("{") - code.count("}")
                if brace_depth <= 0 and "{" in code:
                    if re.search(r"\bcargo\b", code) and ("$@" in code or "$*" in code):
                        wrappers.add(cur_fn)
                    cur_fn = None
            continue
        brace_depth += code.count("{") - code.count("}")
        if re.search(r"\bcargo\b", code) and ("$@" in code or "$*" in code):
            wrappers.add(cur_fn)
        if brace_depth <= 0:
            cur_fn = None
    return wrappers


def is_cargo_command_word(word: str, quoted: bool, wrappers: set[str]) -> bool:
    if quoted:
        return False
    base = word.rsplit("/", 1)[-1]
    return base == "cargo" or word in wrappers


def release_flag_in_args(tokens: list[tuple[str, bool]]) -> str | None:
    """Return the matched release-profile flag before `--`, or None."""
    i = 0
    n = len(tokens)
    while i < n:
        word, _ = tokens[i]
        if word == "--":
            return None
        if word == "--release":
            return "--release"
        if word in ("--profile=release", "--cargo-profile=release"):
            return word
        if word in ("--profile", "--cargo-profile") and i + 1 < n:
            nxt, _ = tokens[i + 1]
            if nxt == "release":
                return f"{word} release"
        i += 1
    return None


def find_release_flag_in_code(code: str, wrappers: set[str], depth: int = 0) -> str | None:
    """Check shell code for an active cargo release-profile invocation."""
    if depth > 4:
        return None
    for tokens in split_simple_commands(code):
        for idx, (word, quoted) in enumerate(tokens):
            base = word.rsplit("/", 1)[-1]
            if not quoted and base in SHELL_NAMES:
                j = idx + 1
                while j < len(tokens):
                    w, q = tokens[j]
                    if not q and SHORT_C_FLAG_RE.match(w) and j + 1 < len(tokens):
                        inner_lines = [
                            (k + 1, ln) for k, ln in enumerate(tokens[j + 1][0].splitlines())
                        ]
                        for _, _, inner_joined, _ in join_continuations(inner_lines):
                            inner_flag = find_release_flag_in_code(
                                inner_joined, wrappers, depth + 1
                            )
                            if inner_flag:
                                return inner_flag
                        break
                    if w == "--":
                        break
                    j += 1
            if is_cargo_command_word(word, quoted, wrappers):
                flag = release_flag_in_args(tokens[idx + 1 :])
                if flag:
                    return flag
    return None


def has_release_why(raw_lines: list[str], start_lineno: int, inline_comments: list[str]) -> bool:
    """True if `# release-why: <reason>` is inline or in the preceding comment block."""
    for c in inline_comments:
        if WHY_RE.search(c):
            return True
    i = start_lineno - 2  # 0-based index of line immediately before start_lineno
    while i >= 0:
        stripped = raw_lines[i].strip()
        if not stripped.startswith("#"):
            break
        if WHY_RE.search(stripped):
            return True
        i -= 1
    return False


def scan_file(rel: str, path: Path) -> tuple[list[tuple[int, str, str]], int]:
    """Return (violations, documented_count) for one file."""
    data = path.read_bytes()
    if is_binary_bytes(data[:8192]):
        return [], 0
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError:
        return [], 0

    raw_lines = text.splitlines()
    if rel in ALLOWLISTED_FILES:
        return [], 1

    is_yaml = rel.endswith((".yml", ".yaml"))
    if is_yaml:
        numbered = extract_yaml_run_lines(raw_lines)
        wrappers: set[str] = set()
    else:
        numbered = [(idx + 1, line) for idx, line in enumerate(raw_lines)]
        wrappers = find_cargo_wrappers(raw_lines)

    violations: list[tuple[int, str, str]] = []
    documented = 0
    for start_ln, _end_ln, joined_code, comments in join_continuations(numbered):
        flag = find_release_flag_in_code(joined_code, wrappers)
        if not flag:
            continue
        if has_release_why(raw_lines, start_ln, comments):
            documented += 1
        else:
            snippet = raw_lines[start_ln - 1].strip()
            violations.append((start_ln, flag, snippet))
    return violations, documented


def main(argv: list[str]) -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument(
        "--root",
        type=Path,
        default=Path(__file__).resolve().parents[2],
        help="repository root to scan (default: this checkout)",
    )
    args = ap.parse_args(argv)
    root = args.root.resolve()
    if not root.is_dir():
        print(f"release-profile-gate: root does not exist: {root}", file=sys.stderr)
        return 2

    files = collect_target_files(root)
    all_violations: list[tuple[str, int, str, str]] = []
    documented_total = 0

    for rel, path in files:
        violations, documented = scan_file(rel, path)
        documented_total += documented
        for lineno, flag, snippet in violations:
            all_violations.append((rel, lineno, flag, snippet))

    if all_violations:
        print(
            "release-profile-gate: FAIL - undocumented cargo release-profile "
            "invocation(s) in CI or test scripts:",
            file=sys.stderr,
        )
        for rel, lineno, flag, snippet in all_violations:
            print(f"  {rel}:{lineno}: ({flag}) {snippet}", file=sys.stderr)
        print(
            "\nWorkspace [profile.release] enables Fat LTO (lto = true, "
            "codegen-units = 16, strip = true).\n"
            "Fix: drop --release / --profile release to use the default "
            "dev/test profile, or if the test genuinely needs a release "
            "binary (size cap, bytes, or runtime speed), add a\n"
            "  # release-why: <reason>\n"
            "comment on the same line or the immediately preceding comment block.",
            file=sys.stderr,
        )
        return 1

    print(
        f"release-profile-gate: OK (scanned {len(files)} files, "
        f"{documented_total} documented/allowlisted release builds)"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
