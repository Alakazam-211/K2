#!/usr/bin/env python3
"""The k2.dev report: every k2.dev string a non-ours build prints, classed.

    python3 scripts/brand/k2dev-report.py [--rules FILE] [--keep FILE]
        [--out FILE] [--mode report|block] CORPUS

CORPUS is a folder of what the build printed (scripts/brand/collect-outputs.sh
writes one file per help and study form). Every k2.dev string in it (k2.dev
itself and any host or URL under it, any case) is listed with its form (the
file), its line, the string, and two classes from the rules file
(default scripts/brand/k2dev-classes.tsv):

  contacted   the program connects to it (an API, a feed, the relay, the
              sign-in edge, a link a person is sent to and opens)
  identifier  never contacted (a provenance id, a schema id, a name in text,
              an example host)

  visible     shown to a person (help text, a study page, an address a
              person sees in a browser bar)
  hidden      only a program reads it

The rules file is tab-separated, first match wins:
    string<TAB><regex><TAB>contacted|identifier<TAB>visible|hidden<TAB><reason>
        The regex is matched against the whole string, ignoring case.
    form<TAB><regex><TAB>hidden<TAB><reason>
        A form (matched against the whole file name) whose output only a
        program reads: every string in it is hidden, whatever its rule says.
A string no rule classes is UNCLASSIFIED.

The keep file of the output judges (default scripts/brand/output-keep.txt)
lets judge b pass a line silently. Its rows that bear on k2.dev (a row that
names k2.dev, or one whose pattern matches over the k2 of a k2.dev string
in this corpus) are listed under their own heading with their row numbers.

--mode (default: the K2DEV_RULE environment variable, else report):
  report  print and write the report; exit 0 whatever it found.
  block   the same, then exit 1 when any string is contacted, visible or
          unclassified.

The report's own file (--out, and any k2dev-report.txt at the corpus's
top) is never read as a form. The summary line goes to stdout, and as the
first line of --out:
    k2.dev report: N strings in M forms; contacted X (visible Y),
    identifier-only Z (visible W); unclassified U
(one line; N counts every place a string is printed).
"""
import os
import re
import sys
from collections import Counter, defaultdict

HERE = os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))

# A k2.dev string: an optional scheme or mail name, host labels (placeholders
# such as <box>, {sub} and * count as labels), k2.dev, then a port and a path.
STRING = re.compile(
    r"(?<![A-Za-z0-9_.-])"
    r"(?:[A-Za-z][A-Za-z0-9+.-]*://)?"
    r"(?:[A-Za-z0-9._%+-]+@)?"
    r"(?:[A-Za-z0-9_*<>{}-]+\.)*"
    r"k2\.dev(?![A-Za-z0-9_-])"
    r"(?::[0-9<>A-Za-z_]+)?"
    r"(?:/[^\s\"'`)\],;|]*)?",
    re.IGNORECASE,
)
TRAIL = ".,:;!?"
# The report's own file in a corpus folder: never read as a form.
REPORT_NAME = "k2dev-report.txt"
# The k2 of k2.dev inside a found string, for the keep rows.
ZONE_K2 = re.compile(r"k2(?=\.dev)", re.IGNORECASE)
NAMES_K2DEV = re.compile(r"k2(\\)?\.dev", re.IGNORECASE)


def read_rules(path):
    strings, forms = [], []
    with open(path, encoding="utf-8") as f:
        for n, line in enumerate(f.read().split("\n"), 1):
            if not line.strip() or line.startswith("#"):
                continue
            cols = line.split("\t")
            if cols[0] == "string" and len(cols) == 5 and cols[2] in ("contacted", "identifier") \
                    and cols[3] in ("visible", "hidden") and cols[4].strip():
                strings.append((n, re.compile(cols[1], re.IGNORECASE), cols[2], cols[3], cols[4]))
            elif cols[0] == "form" and len(cols) == 4 and cols[2] == "hidden" and cols[3].strip():
                forms.append((n, re.compile(cols[1]), cols[3]))
            else:
                sys.exit(f"k2dev-report: {path}:{n}: not a string or form row: {line!r}")
    if not strings:
        sys.exit(f"k2dev-report: {path} has no string rows")
    return strings, forms


def read_keep(path):
    """The keep file's rows: (row number, kind, pattern or line, reason)."""
    rows = []
    with open(path, encoding="utf-8") as f:
        for n, line in enumerate(f.read().split("\n"), 1):
            if not line or line.startswith("#"):
                continue
            cols = line.split("\t")
            if len(cols) != 3 or cols[0] not in ("keep", "debt"):
                sys.exit(f"k2dev-report: {path}:{n}: not a keep or debt row: {line!r}")
            rows.append((n, cols[0], cols[1], cols[2]))
    return rows


def corpus_files(corpus):
    out = []
    for dirpath, dirnames, filenames in os.walk(corpus):
        dirnames.sort()
        for name in sorted(filenames):
            p = os.path.join(dirpath, name)
            out.append((os.path.relpath(p, corpus).replace(os.sep, "/"), p))
    return out


def find(corpus, rules, form_rules, keep_rows, skip):
    """Every k2.dev string: dicts of form, line, string, classes and rows."""
    keep_rx = [(n, re.compile(pat)) for n, kind, pat, _ in keep_rows if kind == "keep"]
    debt_lines = {(n, text) for n, kind, _, text in keep_rows if kind == "debt"}
    found = []
    for rel, path in corpus_files(corpus):
        if os.path.abspath(path) in skip or rel == REPORT_NAME:
            continue
        hidden_form = next((n for n, rx, _ in form_rules if rx.fullmatch(rel)), None)
        with open(path, encoding="utf-8", errors="replace") as f:
            lines = f.read().split("\n")
        for ln, line in enumerate(lines, 1):
            if "k2.dev" not in line.lower():
                continue
            spans = []
            for n, rx in keep_rx:
                spans.extend((n, m.start(), m.end()) for m in rx.finditer(line) if m.end() > m.start())
            debts = sorted(n for n, text in debt_lines if text == line)
            for m in STRING.finditer(line):
                s = m.group(0).rstrip(TRAIL)
                start = m.start()
                rule = next((r for r in rules if r[1].fullmatch(s)), None)
                k2s = [start + z.start() for z in ZONE_K2.finditer(s)]
                keeps = sorted({n for n, a, b in spans for k in k2s if a < k + 2 and k < b} | set(debts))
                item = {"form": rel, "line": ln, "string": s, "keep": keeps}
                if rule is None:
                    item.update(contact="UNCLASSIFIED", visible="UNCLASSIFIED", rule=None)
                else:
                    vis = rule[3]
                    if hidden_form is not None:
                        vis = "hidden"
                    item.update(contact=rule[2], visible=vis, rule=rule[0], form_rule=hidden_form)
                found.append(item)
    return found


def summarise(found):
    forms = {i["form"] for i in found}
    c = [i for i in found if i["contact"] == "contacted"]
    d = [i for i in found if i["contact"] == "identifier"]
    u = [i for i in found if i["contact"] == "UNCLASSIFIED"]
    cv = sum(1 for i in c if i["visible"] == "visible")
    dv = sum(1 for i in d if i["visible"] == "visible")
    return (f"k2.dev report: {len(found)} strings in {len(forms)} forms; contacted {len(c)} (visible {cv}), "
            f"identifier-only {len(d)} (visible {dv}); unclassified {len(u)}")


def shown(path):
    """A path as the report names it: from the repo root when it is in the repo."""
    rel = os.path.relpath(os.path.abspath(path), HERE)
    return path if rel.startswith("..") else rel


def render(found, rules, keep_rows, rules_path, keep_path, mode):
    """The report as lines: the summary, then the sections, then every string."""
    out = [summarise(found), ""]
    distinct = Counter(i["string"] for i in found)
    out.append(f"{len(found)} places, {len(distinct)} distinct strings; mode {mode}; rules {shown(rules_path)}")
    out.append("")
    out.append("== By rule (rules file row, classes, places, distinct strings, reason)")
    by_rule = defaultdict(list)
    for i in found:
        by_rule[i["rule"]].append(i)
    for n, _, contact, vis, why in rules:
        got = by_rule.get(n, [])
        out.append(f"row {n}\t{contact}\t{vis}\t{len(got)} places\t{len({i['string'] for i in got})} strings\t{why}")
    out.append("")
    out.append("== Unclassified (string, places, first form:line)")
    un = [i for i in found if i["rule"] is None]
    firsts = {}
    for i in un:
        firsts.setdefault(i["string"], f"{i['form']}:{i['line']}")
    unc = Counter(i["string"] for i in un)
    if not unc:
        out.append("(none)")
    for s, k in sorted(unc.items(), key=lambda kv: (-kv[1], kv[0])):
        out.append(f"UNCLASSIFIED\t{s}\t{k}\t{firsts[s]}")
    out.append("")
    out.append(f"== The keep file's k2.dev rows ({shown(keep_path)}: row, kind, places it covers, pattern or line, reason)")
    covers = Counter(n for i in found for n in i["keep"])
    listed = 0
    for n, kind, pat, why in keep_rows:
        names = NAMES_K2DEV.search(pat) or (kind == "debt" and NAMES_K2DEV.search(why))
        if names or covers.get(n):
            listed += 1
            text = pat if kind == "keep" else why
            note = why if kind == "keep" else f"debt for judge {pat}"
            out.append(f"row {n}\t{kind}\t{covers.get(n, 0)} places\t{text}\t{note}")
    if not listed:
        out.append("(none)")
    out.append("")
    out.append("== Forms by contacted plus visible places (form, contacted, visible, both, all)")
    per = defaultdict(Counter)
    for i in found:
        p = per[i["form"]]
        p["all"] += 1
        p["contacted"] += i["contact"] == "contacted"
        p["visible"] += i["visible"] == "visible"
        p["both"] += i["contact"] == "contacted" and i["visible"] == "visible"
    ranked = sorted(per.items(), key=lambda kv: (-(kv[1]["contacted"] + kv[1]["visible"]), kv[0]))
    for form, p in ranked[:10]:
        out.append(f"{form}\t{p['contacted']}\t{p['visible']}\t{p['both']}\t{p['all']}")
    if not ranked:
        out.append("(none)")
    head = len(out)
    out.append("")
    out.append("== Every string (form, line, string, contact, visible, rules row, keep rows)")
    for i in found:
        keeps = ",".join(str(n) for n in i["keep"]) or "-"
        out.append(f"{i['form']}\t{i['line']}\t{i['string']}\t{i['contact']}\t{i['visible']}\t{i['rule'] or '-'}\t{keeps}")
    return out, head


def main(argv):
    rules_path = os.path.join(HERE, "scripts", "brand", "k2dev-classes.tsv")
    keep_path = os.path.join(HERE, "scripts", "brand", "output-keep.txt")
    out_path, corpus = None, None
    mode = os.environ.get("K2DEV_RULE", "") or "report"
    args = list(argv)
    while args:
        a = args.pop(0)
        if a == "--rules" and args:
            rules_path = args.pop(0)
        elif a == "--keep" and args:
            keep_path = args.pop(0)
        elif a == "--out" and args:
            out_path = args.pop(0)
        elif a == "--mode" and args:
            mode = args.pop(0)
        elif not a.startswith("-") and corpus is None:
            corpus = a
        else:
            corpus = None
            break
    usage = "usage: k2dev-report.py [--rules FILE] [--keep FILE] [--out FILE] [--mode report|block] <corpus folder>"
    if not corpus or not os.path.isdir(corpus):
        sys.exit(usage)
    if mode not in ("report", "block"):
        sys.exit(f"k2dev-report: the mode is report or block, not {mode!r} (K2DEV_RULE or --mode)")
    rules, form_rules = read_rules(rules_path)
    keep_rows = read_keep(keep_path)
    files = corpus_files(corpus)
    if not files:
        sys.exit(f"k2dev-report: {corpus} holds no files")
    skip = {os.path.abspath(out_path)} if out_path else set()
    found = find(corpus, rules, form_rules, keep_rows, skip)
    lines, head = render(found, rules, keep_rows, rules_path, keep_path, mode)
    if out_path:
        with open(out_path, "w", encoding="utf-8") as f:
            f.write("\n".join(lines) + "\n")
    print("\n".join(lines[:head]))
    if out_path:
        print(f"k2dev-report: every string is in {out_path}")
    if mode == "block":
        bad = [i for i in found if i["contact"] != "identifier" or i["visible"] != "hidden"]
        if bad:
            kinds = Counter("unclassified" if i["rule"] is None else
                            "contacted" if i["contact"] == "contacted" else "visible" for i in bad)
            print(f"k2dev-report: BLOCKED: {len(bad)} k2.dev strings a non-ours build may not print "
                  f"({', '.join(f'{k} {v}' for k, v in sorted(kinds.items()))})", file=sys.stderr)
            for i in bad[:20]:
                print(f"  {i['form']}:{i['line']}: {i['string']} ({i['contact']}, {i['visible']})", file=sys.stderr)
            return 1
        print("k2dev-report: block: no contacted, visible or unclassified k2.dev string")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
