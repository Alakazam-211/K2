# ── k2 db / k2 store (workspace data sidecar) ─────────────────────────

_db_err() {
    local code="$1" hint="$2"
    CODE="$code" HINT="$hint" python3 -c 'import json,os
print(json.dumps({"error": {"code": os.environ["CODE"], "hint": os.environ["HINT"]}},
                 ensure_ascii=False, separators=(",", ":")))' >&2 \
        || echo "Error ($code): $hint" >&2
}

_db_py() {
    ABASE="$BASE_URL" ATOKEN="$TOKEN" D_WS_PATH="$PROJECT" \
    D_VERB="${D_VERB:-}" D_JSON="${D_JSON:-false}" \
    D_ID="${D_ID:-}" D_NAME="${D_NAME:-}" D_OUT="${D_OUT:-}" \
    D_FILE="${D_FILE:-}" D_DIR="${D_DIR:-}" D_YES="${D_YES:-false}" \
    D_HEALTH="${D_HEALTH:-false}" D_DOC_ID="${D_DOC_ID:-}" \
    D_DOC_JSON="${D_DOC_JSON:-}" D_WHERE="${D_WHERE:-}" D_LIMIT="${D_LIMIT:-}" \
    D_GRANTEE="${D_GRANTEE:-}" D_DB="${D_DB:-}" D_LEVEL="${D_LEVEL:-}" \
    D_MANAGE="${D_MANAGE:-false}" D_ROLE="${D_ROLE:-}" D_ACCESS="${D_ACCESS:-}" \
    D_RELATIONS="${D_RELATIONS:-[]}" D_MAJOR="${D_MAJOR:-}" \
    D_REVEAL="${D_REVEAL:-false}" D_AS="${D_AS:-}" D_PERM_NOTE="${_K2_PERMISSION_NOTE:-}" \
    D_ALLOW="${D_ALLOW:-false}" D_DRY="${D_DRY:-false}" D_NO_LEDGER="${D_NO_LEDGER:-false}" \
    D_SQL_FILE="${D_SQL_FILE:-}" D_VERSION="${D_VERSION:-}" D_MIG_NAME="${D_MIG_NAME:-}" \
    _K5_PY_HTTP="$_K5_PY_HTTP" _K5_PY_HEADERS="$(_k5_py_headers)" python3 - <<'PYEOF'
import json, os, sys, urllib.error, urllib.parse, urllib.request
# Loopback and plain http skip the proxy; remote https may use it.
exec(os.environ["_K2_PY_PROXY_RULE"])
exec(os.environ.pop("_K5_PY_HTTP"))

base = os.environ["ABASE"]
token = os.environ["ATOKEN"]
verb = os.environ["D_VERB"]
as_json = os.environ.get("D_JSON") == "true"
ws_path = os.environ.get("D_WS_PATH", "")

def dumps(obj):
    return json.dumps(obj, ensure_ascii=False, separators=(",", ":"))

def die(err, exit_code=None):
    if isinstance(err, str):
        err = {"code": "error", "hint": err}
    code = err.get("code", "error")
    hint = err.get("hint", "")
    if code in ("forbidden", "owner_only") and "ask your human" not in hint:
        hint = (hint + " — " if hint else "") + "requires owner/admin — ask your human"
    sys.stderr.write(dumps({"error": {"code": code, "hint": hint}}) + "\n")
    refused = ("gated", "forbidden", "owner_only", "unknown_major", "unsupported_major", "preview_major",
               "major_eol", "not_upward", "cluster_refused", "helper_needed", "db_upgrade_off",
               "major_mismatch", "import_unresolved", "import_target_not_empty",
               "import_migrations_folder", "roles_conflict")
    if exit_code is None:
        exit_code = 3 if code in refused else 2 if code == "usage" else 1
    sys.exit(exit_code)

def request(method, route, params=None, body=None, timeout=60):
    qs = urllib.parse.urlencode(params or {})
    url = base + route + ("?" + qs if qs else "")
    data = dumps(body).encode() if body is not None else None
    req = urllib.request.Request(url, data=data, method=method)
    if token:
        req.add_header("Authorization", "Bearer " + token)
    if data is not None:
        req.add_header("Content-Type", "application/json")
    try:
        with urllib.request.urlopen(k5_request(req), timeout=timeout) as resp:
            raw = resp.read().decode("utf-8", "replace")
            return resp.status, raw
    except urllib.error.HTTPError as e:
        raw = e.read().decode("utf-8", "replace")
        return e.code, raw
    except Exception as e:
        die({"code": "error", "hint": "daemon unreachable: %s" % e})

def load(raw):
    try:
        return json.loads(raw) if raw else {}
    except Exception:
        return {"raw": raw}

def print_import(r):
    # k2 db import supabase's report (prd-app-supabase-compat-v1 S2).
    print("%s %s" % ("would import into" if r.get("dryRun") else "imported into", r.get("db")))
    dropped = r.get("dropped") or {}
    sch = dropped.get("schemas") or {}
    if sch:
        print("dropped:    Supabase's own schemas %s" % ", ".join("%s (%s)" % (k, v) for k, v in sch.items()))
    if dropped.get("extensions"):
        print("dropped:    extensions %s" % ", ".join(dropped["extensions"]))
    c = r.get("carried") or {}
    print("carried:    %s table(s), %s function(s), %s policy(ies); extensions %s" % (
        c.get("tables"), c.get("functions"), c.get("policies"), ", ".join(c.get("extensions") or []) or "none"))
    for x in c.get("onSupabaseTables") or []:
        print("kept:       %s" % x)
    g = r.get("grants") or {}
    print("grants:     %s kept for anon/authenticated/service_role; %s to Supabase's own roles dropped" % (g.get("kept"), g.get("droppedSupabase")))
    if g.get("droppedRoles"):
        print("warning:    grants to %s dropped (an App's own roles aren't carried)" % ", ".join(g["droppedRoles"]))
    for t in r.get("forceLifted") or []:
        print("warning:    FORCE ROW LEVEL SECURITY lifted on %s" % t)
    print("auth.users: %s row(s), ids kept, no passwords" % r.get("authUsers"))
    s = r.get("storage") or {}
    print("storage:    %s bucket(s), %s object row(s); the files themselves are copied separately" % (s.get("buckets"), s.get("objects")))
    if r.get("columnsNotCarried"):
        print("not carried: %s" % ", ".join(r["columnsNotCarried"]))
    m = r.get("migrations") or {}
    if m.get("count"):
        pairs = ["%s -> %s" % (x.get("supabase"), x.get("renamed")) for x in (m.get("map") or [])[:5]]
        print("migrations: %s renamed (%s%s); map in %s" % (m["count"], ", ".join(pairs), ", ..." if m["count"] > 5 else "", m.get("mapFile")))
    for u in r.get("unresolved") or []:
        print("unresolved: %s -> %s" % (u.get("object"), u.get("reference")))
    for n in r.get("notes") or []:
        print("note:       %s" % n)
    for n in r.get("next") or []:
        print("next:       %s" % n)

status, raw = 0, ""
d = {}

if verb == "status":
    params = {}
    if os.environ.get("D_HEALTH") == "true":
        params["health"] = "1"
    status, raw = request("GET", "/cli/db/status", params)
    d = load(raw)
elif verb == "enable":
    status, raw = request("POST", "/cli/db/server/enable", body={})
    d = load(raw)
elif verb == "disable":
    status, raw = request("POST", "/cli/db/server/disable", body={})
    d = load(raw)
elif verb == "uninstall":
    status, raw = request("POST", "/cli/db/server/uninstall", body={})
    d = load(raw)
elif verb == "doctor":
    status, raw = request("POST", "/cli/db/doctor", body={})
    d = load(raw)
elif verb == "create":
    body = {"project": ws_path}
    if os.environ.get("D_ID"):
        body["clientId"] = os.environ["D_ID"]
    if os.environ.get("D_NAME"):
        body["name"] = os.environ["D_NAME"]
    if os.environ.get("D_ACCESS"):
        body["access"] = os.environ["D_ACCESS"]
    if os.environ.get("D_TEST") == "true":
        body["test"] = True
    if os.environ.get("D_MAJOR"):
        body["major"] = int(os.environ["D_MAJOR"])
    status, raw = request("POST", "/cli/db/create", body=body)
    d = load(raw)
elif verb == "clusters":
    status, raw = request("GET", "/cli/db/status", {})
    d = load(raw)
    if isinstance(d, dict) and d.get("ok") is not False:
        d = {"ok": True, "clusters": d.get("clusters") or [], "databases": d.get("databases") or [],
             "defaultMajor": d.get("defaultMajor"), "defaultMajorPinned": d.get("defaultMajorPinned"),
             "defaultMajorSource": d.get("defaultMajorSource"),
             "upgradeAvailable": d.get("upgradeAvailable") or []}
        # 0.46.11: the helper's view, named clusters and (--health) each K2
        # cluster's health block, from GET /cli/db/clusters.
        cstatus, craw = request("GET", "/cli/db/clusters", {"health": "1"} if os.environ.get("D_HEALTH") == "true" else {})
        cd = load(craw)
        if cstatus == 200 and isinstance(cd, dict) and isinstance(cd.get("clusters"), list):
            d["clusters"] = cd["clusters"]
            if cd.get("helperView"):
                d["helperView"] = cd["helperView"]
elif verb == "default_major":
    status, raw = request("POST", "/cli/db/server/default-major", body={"major": int(os.environ.get("D_MAJOR") or 0)})
    d = load(raw)
elif verb == "list":
    status, raw = request("GET", "/cli/db/list", {"project": ws_path})
    d = load(raw)
elif verb == "dsn":
    params = {"project": ws_path}
    if os.environ.get("D_TEST") == "true":
        params["test"] = "1"
    if os.environ.get("D_ACTOR"):
        params["actor"] = os.environ["D_ACTOR"]
    if os.environ.get("D_REF") == "true":
        params["ref"] = "1"
    if os.environ.get("D_DB"):
        params["db"] = os.environ["D_DB"]
    if os.environ.get("D_REVEAL") == "true":
        params["reveal"] = "1"
    if os.environ.get("D_AS"):
        params["as"] = os.environ["D_AS"]
    status, raw = request("GET", "/cli/db/dsn", params)
    d = load(raw)
elif verb == "migrate":
    body = {"project": ws_path}
    if os.environ.get("D_DIR"):
        body["dir"] = os.environ["D_DIR"]
    if os.environ.get("D_DB"):
        body["db"] = os.environ["D_DB"]
    if os.environ.get("D_SQL_FILE"):
        # --sql <file|->: the bash side saved stdin to a private file first.
        with open(os.environ["D_SQL_FILE"], encoding="utf-8") as f:
            body["sql"] = f.read()
        body["version"] = os.environ.get("D_VERSION", "")
        body["name"] = os.environ.get("D_MIG_NAME", "")
    status, raw = request("POST", "/cli/db/migrate", body=body, timeout=3600)
    d = load(raw)
elif verb == "dump":
    body = {"project": ws_path}
    if os.environ.get("D_OUT"):
        body["out"] = os.environ["D_OUT"]
    if os.environ.get("D_DB"):
        body["db"] = os.environ["D_DB"]
    status, raw = request("POST", "/cli/db/dump", body=body)
    d = load(raw)
elif verb == "restore":
    body = {"project": ws_path, "file": os.environ.get("D_FILE", "")}
    if os.environ.get("D_DB"):
        body["db"] = os.environ["D_DB"]
    status, raw = request("POST", "/cli/db/restore", body=body)
    d = load(raw)
elif verb == "import-supabase":
    body = {"project": ws_path, "file": os.environ.get("D_FILE", ""), "db": os.environ.get("D_DB", "")}
    if os.environ.get("D_ALLOW") == "true":
        body["allowUnresolved"] = True
    if os.environ.get("D_DRY") == "true":
        body["dryRun"] = True
    if os.environ.get("D_NO_LEDGER") == "true":
        body["keepSchemaMigrations"] = False
    status, raw = request("POST", "/cli/db/import/supabase", body=body, timeout=6 * 3600)
    d = load(raw)
    # A refusal still carries the report (what was unresolved, what was
    # loaded before a failure): print it before the error.
    if isinstance(d, dict) and isinstance(d.get("report"), dict):
        if as_json:
            print(dumps(d["report"]))
        else:
            print_import(d["report"])
elif verb == "drop":
    body = {"project": ws_path, "yes": os.environ.get("D_YES") == "true"}
    if os.environ.get("D_TEST") == "true":
        body["test"] = True
    if os.environ.get("D_DB"):
        body["db"] = os.environ["D_DB"]
    status, raw = request("POST", "/cli/db/drop", body=body)
    d = load(raw)
elif verb == "grant":
    try:
        relations = json.loads(os.environ.get("D_RELATIONS") or "[]")
    except Exception:
        die({"code": "usage", "hint": "relations must be a JSON array"})
    if not isinstance(relations, list) or not all(isinstance(x, str) for x in relations):
        die({"code": "usage", "hint": "relations must be a JSON array of strings"})
    body = {
        "project": os.environ.get("D_GRANTEE", ""),
        "db": os.environ.get("D_DB", ""),
        "level": os.environ.get("D_LEVEL", ""),
        "manage": os.environ.get("D_MANAGE") == "true",
        "relations": relations,
    }
    status, raw = request("POST", "/cli/db/grant", body=body)
    d = load(raw)
elif verb == "revoke":
    body = {
        "project": os.environ.get("D_GRANTEE", ""),
        "db": os.environ.get("D_DB", ""),
    }
    status, raw = request("POST", "/cli/db/revoke", body=body)
    d = load(raw)
elif verb == "bind":
    body = {"project": ws_path, "role": os.environ.get("D_ROLE", "")}
    if os.environ.get("D_DB"):
        body["db"] = os.environ["D_DB"]
    status, raw = request("POST", "/cli/db/bind", body=body)
    d = load(raw)
elif verb == "store_create":
    status, raw = request("POST", "/cli/store/create", body={"project": ws_path, "name": os.environ.get("D_NAME", "")})
    d = load(raw)
elif verb == "store_list":
    status, raw = request("GET", "/cli/store/list", {"project": ws_path})
    d = load(raw)
elif verb == "store_put":
    doc = {}
    rawj = os.environ.get("D_DOC_JSON") or "{}"
    try:
        doc = json.loads(rawj)
    except Exception:
        die({"code": "usage", "hint": "--json body must be JSON"})
    body = {"project": ws_path, "name": os.environ.get("D_NAME", ""), "id": os.environ.get("D_DOC_ID", ""), "json": doc}
    status, raw = request("POST", "/cli/store/put", body=body)
    d = load(raw)
elif verb == "store_get":
    status, raw = request("GET", "/cli/store/get", {"project": ws_path, "name": os.environ.get("D_NAME", ""), "id": os.environ.get("D_DOC_ID", "")})
    d = load(raw)
elif verb == "store_query":
    params = {"project": ws_path, "name": os.environ.get("D_NAME", "")}
    if os.environ.get("D_LIMIT"):
        params["limit"] = os.environ["D_LIMIT"]
    status, raw = request("GET", "/cli/store/query", params)
    d = load(raw)
elif verb == "store_rm":
    status, raw = request("POST", "/cli/store/rm", body={"project": ws_path, "name": os.environ.get("D_NAME", ""), "id": os.environ.get("D_DOC_ID", "")})
    d = load(raw)
elif verb == "store_drop":
    status, raw = request("POST", "/cli/store/drop", body={"project": ws_path, "name": os.environ.get("D_NAME", "")})
    d = load(raw)
else:
    die({"code": "usage", "hint": "unknown db/store verb"})

# 0.46.11 (field report F4): a refusal's `permission` object (the daemon
# adds it while permission cards are on for this agent) becomes the one
# closing line every other family prints: "Ask with: k2 permission request
# …" or "It can't be requested." The CLI's exit trap prints it after the
# error line (the note file is _permission_note's).
def note_permission(v):
    p = v.get("permission") if isinstance(v, dict) else None; p = dict(p, command="k2 <tail>".replace("<tail>", p["tail"])) if isinstance(p, dict) and isinstance(p.get("tail"), str) and p["tail"] else p
    path = os.environ.get("D_PERM_NOTE") or ""
    if not isinstance(p, dict) or not path:
        return
    lines = []
    cmd = p.get("command")
    if isinstance(cmd, str) and cmd:
        lines.append("Ask with: " + cmd)
    elif p.get("requestable") is False:
        if isinstance(p.get("hint"), str) and p["hint"]:
            lines.append(p["hint"])
        lines.extend(["It can't be requested."] + ([__import__("os").environ["_K2_NO_CARD_FEEDBACK"]] if p.get("feedback") is True else []))
    if lines:
        try:
            with open(path, "w") as f:
                f.write("\n".join(lines) + "\n")
        except Exception:
            sys.stderr.write("\n".join(lines) + "\n")

if isinstance(d, dict) and d.get("ok") is False and isinstance(d.get("error"), dict):
    note_permission(d)
    die(d["error"])
if status and int(status) >= 400:
    note_permission(d)
    if isinstance(d, dict) and isinstance(d.get("error"), dict):
        die(d["error"])
    die({"code": "error", "hint": raw[:400] or ("HTTP %s" % status)})

if as_json:
    print(dumps(d) if not isinstance(d, str) else d)
    sys.exit(0)

if verb == "status":
    print("supported: %s" % d.get("supported"))
    print("state:     %s" % d.get("state"))
    if d.get("installedMajor") is not None:
        print("pg major:  %s" % d.get("installedMajor"))
    if d.get("listen"):
        print("listen:    %s" % d.get("listen"))
    port = d.get("port")
    if port is not None:
        print("port:      %s" % port)
    if d.get("publishHint"):
        print("off-box:   %s" % d["publishHint"])
    if d.get("lastError"):
        print("last error: %s" % d["lastError"])
    if d.get("defaultMajor") is not None:
        src = {"set": " (set: k2 db default-major)", "primary": " (this box's 5432 cluster)", "new-install": " (K2's new-install default)"}
        print("new dbs:   Postgres %s%s" % (d.get("defaultMajor"), src.get(d.get("defaultMajorSource"), "")))
    for c in d.get("clusters") or []:
        print("cluster:   Postgres %s on %s (%s, %s)" % (c.get("major"), c.get("port"), c.get("role"), c.get("state")))
    for u in d.get("upgradeAvailable") or []:
        if u.get("check"):
            print("upgrade:   %s on %s → %s available: %s" % (u.get("name"), u.get("from"), "/".join(str(x) for x in u.get("to") or []), u.get("check")))
        else:
            print("upgrade:   %s on %s → %s available, once Postgres runs" % (u.get("name"), u.get("from"), "/".join(str(x) for x in u.get("to") or [])))
    blocked = d.get("upgradeBlocked")
    if isinstance(blocked, dict) and (d.get("upgradeAvailable") or []):
        print("first:     %s" % blocked.get("hint"))
    for s in d.get("pgStale") or []:
        print("outdated:  %s still runs the Postgres it started with; %s%s was installed since. %s" % (
            s.get("name"), s.get("package"), (" " + s["installedVersion"]) if s.get("installedVersion") else "", s.get("fix")))
elif verb == "clusters":
    cl = d.get("clusters") or []
    print("%s cluster(s) · new databases go on Postgres %s%s" % (len(cl), d.get("defaultMajor"), " (pinned)" if d.get("defaultMajorPinned") else ""))
    for c in cl:
        label = c.get("label") or ("%s/%s" % (c.get("major"), c.get("name") or "main"))
        named = (c.get("name") or "main") != "main"
        if named:
            n = len([x for x in d.get("databases") or [] if x.get("cluster") == label])
        else:
            n = len([x for x in d.get("databases") or [] if x.get("major") == c.get("major") and not x.get("cluster")])
        extra = ""
        if c.get("role") == "foreign":
            extra = "  made outside K2: never touched"
        elif named:
            extra = "  named%s" % (", WAL archive" if c.get("walArchive") else "")
        print("  %-14s port %s  %s  %s/%s  %s database(s)%s" % (label, c.get("port"), c.get("unit"), c.get("role"), c.get("state"), n, extra))
        h = c.get("health")
        if isinstance(h, dict):
            if h.get("error"):
                print("      health: %s" % h["error"])
            elif h.get("online") is False:
                print("      health: not running")
            else:
                sizes = ", ".join("%s %s MB" % (x.get("name"), round((x.get("bytes") or 0) / 1048576)) for x in h.get("databases") or [])
                a = h.get("archiver") or {}
                print("      %s/%s connections · %s" % (h.get("connections"), h.get("maxConnections"), sizes or "no databases"))
                if h.get("archiveMode") == "on":
                    print("      WAL archive: %s archived (last %s), %s failed (last %s)" % (a.get("archivedCount"), a.get("lastArchivedAt") or "-", a.get("failedCount"), a.get("lastFailedAt") or "-"))
                if a.get("currentLsn"):
                    print("      current WAL position: %s" % a["currentLsn"])
    for u in d.get("upgradeAvailable") or []:
        print("  upgrade available: %s (%s → %s)" % (u.get("name"), u.get("from"), "/".join(str(x) for x in u.get("to") or [])))
elif verb == "default_major":
    print("new databases go on Postgres %s" % d.get("defaultMajor"))
elif verb in ("enable", "disable", "uninstall"):
    print("state: %s" % d.get("state"))
elif verb == "create":
    print("created %s%s" % (d.get("name"), (" on Postgres %s" % d["major"]) if d.get("major") else ""))
    if d.get("majorNote"):
        print("note: %s" % d["majorNote"])
    if d.get("existing"):
        print("(already there: same --id or name)")
    if d.get("dsn"):
        print("dsn: %s" % d.get("dsn"))
    if d.get("migratorDsn"):
        print("migratorDsn: %s" % d.get("migratorDsn"))
    if d.get("dsnHint"):
        print("no password shown; %s" % d["dsnHint"])
    kept = d.get("kept") or {}
    if kept.get("ref"):
        print("kept:     %s as %s (this workspace's default database)" % (kept.get("ref"), kept.get("name")))
    elif kept.get("error"):
        print("kept:     no DATABASE_URL reference (%s)" % kept["error"])
    cap = d.get("cap") or {}
    if cap:
        print("cap %s/%s used" % (cap.get("used"), cap.get("cap") if cap.get("cap") else "unlimited"))
    for a in d.get("apps") or []:
        print("app:      %s" % a.get("note"))
    if d.get("next"):
        print("next:     %s (an App's own login and DATABASE_URL, checked live)" % d["next"])
elif verb == "dsn":
    if d.get("ref"):
        print(d["ref"])
        if d.get("name") and d.get("name") != "DATABASE_URL":
            print("kept as %s" % d["name"], file=sys.stderr)
    else:
        print(d.get("dsn") or "")
        if d.get("dsnHasPassword") is False and d.get("dsnHint"):
            print(d["dsnHint"], file=sys.stderr)
        elif d.get("dsnHasPassword") is True:
            print("this printed a password: keep it out of chats, logs, notes and git (k2 db run -- <cmd> needs no copy)", file=sys.stderr)
elif verb == "list":
    dbs = d.get("databases") or []
    print("%s database(s)" % len(dbs))
    for row in dbs:
        print("  %s  %s" % (row.get("name"), row.get("status")))
elif verb == "migrate":
    applied = d.get("applied") or []
    discovered = d.get("discovered") or 0
    if applied:
        print("applied: %s" % ", ".join(applied))
    elif d.get("noop") and discovered > 0:
        print("migrations: already applied")
    else:
        print("applied: %s" % ", ".join(applied))
elif verb == "dump":
    print("dump: %s" % d.get("path"))
elif verb == "restore":
    print("restored %s" % d.get("restored"))
elif verb == "import-supabase":
    print_import(d)
elif verb == "drop":
    print("dropped %s" % d.get("dropped"))
    for a in d.get("apps") or []:
        print("app:      %s" % a.get("note"))
elif verb == "grant":
    print("granted %s on %s to %s" % (d.get("level"), d.get("name"), d.get("projectId")))
    if d.get("canManage"):
        print("can_manage: true")
    for a in d.get("apps") or []:
        print("app:      %s" % a.get("note"))
elif verb == "revoke":
    print("revoked %s from %s" % (d.get("name"), d.get("projectId")))
    for a in d.get("apps") or []:
        print("app:      %s" % a.get("note"))
elif verb == "bind":
    print("bind role: %s" % d.get("bindRole"))
elif verb == "doctor":
    print("ok:       %s" % d.get("ok"))
    print("baked:    %s" % d.get("baked"))
    print("unit:     %s" % d.get("unit"))
    print("select1:  %s" % d.get("select1"))
    print("major:    recorded %s · live %s%s" % (d.get("installedMajor"), d.get("liveMajor"),
          "  MISMATCH" if d.get("majorMismatch") else ""))
    for c in d.get("clusters") or []:
        print("cluster:  Postgres %s port %s %s (%s) · %s database(s)" % (
            c.get("major"), c.get("port"), c.get("unit"), c.get("unitState"), c.get("databases")))
    ram = d.get("ram") or {}
    cur = ram.get("currentBytes")
    mx = ram.get("maxBytes")
    print("rss:      %s / %s  (MemoryHigh=%s MemoryMax=%s withinCap=%s)" % (
        cur, mx, ram.get("high"), ram.get("max"), ram.get("withinCap")))
    print("ram unit: %s  oom=%s  dropinOk=%s" % (
        ram.get("unit"), ram.get("oomTarget"), ram.get("dropinOk")))
    gucs = d.get("gucs") or {}
    print("gucsOk:   %s" % d.get("gucsOk"))
    for k in ("shared_buffers", "work_mem", "max_connections", "max_parallel_workers",
              "statement_timeout", "idle_in_transaction_session_timeout", "temp_file_limit"):
        if k in gucs:
            print("  %s = %s" % (k, gucs.get(k)))
    if d.get("hint"):
        print("hint:     %s" % d.get("hint"))
else:
    print(dumps(d))
sys.exit(0)
PYEOF
}

cmd_help_db() {
    cat <<'EOF'
%include cli/text/help/db.txt
EOF
}

cmd_help_store() {
    cat <<'EOF'
%include cli/text/help/store.txt
EOF
}

# R10: strip --workspace|--project into global PROJECT for _db_py (D_WS_PATH).
# Remaining argv in _db_ws_args. bash 3.2 + set -u rejects empty arrays.
_db_ws_args=()
_db_take_workspace_flags() {
    _db_ws_args=()
    while [ $# -gt 0 ]; do
        case "$1" in
            --workspace|--project)
                if [ $# -lt 2 ] || [ -z "${2:-}" ] || [ "${2:0:1}" = "-" ]; then
                    _db_err "usage" "$1 requires a workspace path, handle, or uuid"
                    exit 2
                fi
                _wiki_apply_project "$2"
                export K2_PROJECT_PATH="$PROJECT" K5_PROJECT_PATH="$PROJECT"
                shift 2 ;;
            --workspace=*|--project=*)
                local sel="${1#*=}"
                if [ -z "$sel" ]; then
                    _db_err "usage" "${1%%=*} requires a workspace path, handle, or uuid"
                    exit 2
                fi
                _wiki_apply_project "$sel"
                export K2_PROJECT_PATH="$PROJECT" K5_PROJECT_PATH="$PROJECT"
                shift ;;
            *) _db_ws_args+=("$1"); shift ;;
        esac
    done
}

# `k2 db home [--keep k2.db|k2so.db] [--json]` — where K2 keeps its own
# database (prd-k2-db-rename-v1). Reading: the owner or an Admin. --keep
# (owner only) chooses the copy to keep when two hold workspaces; the
# next K2 start moves the other into ~/.k2/db-quarantine (never deleted).
_db_home() {
    local keep="" as_json=false
    while [ $# -gt 0 ]; do
        case "$1" in
            --keep) keep="${2:-}"; shift 2 || { _db_err "usage" "--keep needs k2.db or k2so.db"; exit 2; } ;;
            --keep=*) keep="${1#--keep=}"; shift ;;
            --json) as_json=true; shift ;;
            -h|--help|help) cmd_help_db; exit 0 ;;
            *) _db_err "usage" "k2 db home [--keep k2.db|k2so.db] [--json]"; exit 2 ;;
        esac
    done
    local out rc=0
    if [ -n "$keep" ]; then
        case "$keep" in k2.db|k2so.db) ;; *) _db_err "usage" "--keep must be k2.db or k2so.db"; exit 2 ;; esac
        out="$(cli_request_post "/cli/db-home/keep" "keep=$(urlencode "$keep")")" || rc=$?
    else
        out="$(cli_request "/cli/db-home")" || rc=$?
    fi
    [ "$rc" -eq 0 ] || exit "$rc"
    D_OUT="$out" D_JSON="$as_json" python3 -c '
import json, os, sys
raw = os.environ["D_OUT"]
try:
    v = json.loads(raw)
except Exception:
    print(raw); sys.exit(1)
if os.environ["D_JSON"] == "true":
    print(json.dumps(v, ensure_ascii=False)); sys.exit(0 if v.get("ok", True) else 3)
err = v.get("error")
if err:
    print("Error (%s): %s" % (err.get("code"), err.get("hint")), file=sys.stderr)
    sys.exit(2 if err.get("code") == "usage" else 3)
if "message" in v:
    print(v["message"]); sys.exit(0)
h = v.get("homeDb") or {}
print("K2 database:  %s (%s)" % (h.get("file") or "?", h.get("outcome") or "not started"))
if h.get("reason"): print("why:          %s" % h["reason"])
if h.get("markerAt"): print("switched at:  %s" % h["markerAt"])
if h.get("held"): print("on hold:      %s/db-switch-hold exists (the switch waits)" % h.get("dir", "~/.k2"))
b = h.get("blocked") or {}
if b.get("message"): print("\n" + b["message"])
c = h.get("choice") or {}
if c.get("keep"): print("\nChosen: keep %s (applies at the next K2 start)." % c["keep"])
'
}

# `--db` needs a value (a database name, id or create --id; k2 db list).
_db_need_db_value() {
    if [ $# -lt 2 ] || [ -z "${2:-}" ] || [ "${2:0:1}" = "-" ]; then
        _db_err "usage" "--db needs a database name or id (k2 db list)"
        exit 2
    fi
}

# `k2 db cap [<n>|default] [--workspace WS] [--json]`: show or set how many
# ACTIVE databases a workspace (= its agent) may hold (projects.db_active_cap;
# unset = the default 25; 0 = unlimited; test databases don't count).
# Showing: anyone who can list the workspace's databases. Setting: the
# owner (the owner token, or a person signed in to this server) through
# POST /cli/workspace/set; an agent's passport is refused (exit 3): an
# agent never raises its own cap.
_db_cap() {
    local val="$1" as_json="$2"
    local ws_path="${PROJECT:-}"
    [ -n "$ws_path" ] || ws_path="$(pwd)"
    if [ -z "$val" ]; then
        local out rc=0
        out="$(cli_request "/cli/db/list" "project=$(urlencode "$ws_path")")" || rc=$?
        [ "$rc" -eq 0 ] || exit "$rc"
        D_OUT="$out" D_JSON="$as_json" python3 -c '
import json, os, sys
raw = os.environ["D_OUT"]
try:
    v = json.loads(raw)
except Exception:
    print(raw); sys.exit(1)
err = v.get("error")
if err:
    e = err if isinstance(err, dict) else {"code": "error", "hint": str(err)}
    print(json.dumps({"error": e}), file=sys.stderr)
    sys.exit(3 if e.get("code") in ("forbidden", "owner_only", "unsupported") else 1)
cap = v.get("cap")
if os.environ["D_JSON"] == "true":
    print(json.dumps({"ok": True, "cap": cap, "unlimited": cap == 0})); sys.exit(0)
print("database cap: %s" % ("unlimited (0)" if cap == 0 else cap))
print("the owner sets it: k2 db cap <n> [--workspace WS]   (0 = unlimited, default = back to 25)")
'
        return
    fi
    local stored
    case "$val" in
        default) stored="default" ;;
        *[!0-9]*) _db_err "usage" "k2 db cap takes a whole number (0 = unlimited) or 'default'"; exit 2 ;;
        *)
            [ "${#val}" -le 6 ] || { _db_err "usage" "k2 db cap: at most 999999 (0 = unlimited)"; exit 2; }
            stored="$((10#$val))" ;;
    esac
    local body out rc=0
    body="$(python3 -c 'import json,sys
print(json.dumps({"project": sys.argv[1], "fields": {"db_active_cap": sys.argv[2]}}))' "$ws_path" "$stored")"
    out="$(cli_post_json "/cli/workspace/set" "$body")" || rc=$?
    [ "$rc" -eq 0 ] || { _db_err "error" "could not reach the K2 daemon"; exit 1; }
    D_OUT="$out" D_JSON="$as_json" D_STORED="$stored" python3 -c '
import json, os, sys
raw = os.environ["D_OUT"]
try:
    v = json.loads(raw)
except Exception:
    print(json.dumps({"error": {"code": "error", "hint": raw[:200] or "no answer from the K2 daemon"}}), file=sys.stderr); sys.exit(1)
err = v.get("error")
if err or v.get("ok") is False:
    hint = (err.get("hint") or err.get("code")) if isinstance(err, dict) else str(err or v.get("message") or raw[:200])
    if "token" in hint or v.get("error") == "role_required":
        print(json.dumps({"error": {"code": "owner_only", "hint": "only the owner sets a workspace database cap (an agent never raises its own) — ask your human to run: k2 db cap <n> --workspace <ws>"}}), file=sys.stderr)
        sys.exit(3)
    print(json.dumps({"error": {"code": "usage" if "db_active_cap" in hint else "error", "hint": hint}}), file=sys.stderr)
    sys.exit(2 if "db_active_cap" in hint else 1)
stored = os.environ["D_STORED"]
cap = None if stored == "default" else int(stored)
out = {"ok": True, "cap": 25 if cap is None else cap, "default": cap is None, "unlimited": cap == 0}
if os.environ["D_JSON"] == "true":
    print(json.dumps(out)); sys.exit(0)
print("database cap: %s%s" % ("unlimited (0)" if cap == 0 else out["cap"], " (the default)" if cap is None else ""))
'
}

# `POST /cli/db/clusters` (named Postgres clusters, 0.46.11): print the
# refusal ({"error":{code,hint}} on stderr; exit 2 usage, 3 refused) or the
# answer (`--json` raw).
# _db_named_post <body> <as_json> <what> [<path>] [<max seconds>]: the
# wait is the caller's own word, never the environment. A restore or a
# drill waits for the whole replay (the daemon caps it at 6 h): those
# verbs pass 21900. The rest wait 900.
_db_named_post() {
    local body="$1" as_json="$2" what="$3" path="${4:-/cli/db/clusters}" max_time="${5:-900}"
    _compute_split "$(K2_CP_MAX_TIME="$max_time" _compute_send POST "$path" "$body")"
    if [ "$_CP_STATUS" != "200" ]; then
        printf '%s' "$_CP_BODY" | python3 -c 'import json,sys
raw=sys.stdin.read()
try: v=json.loads(raw)
except Exception: v={"error":{"code":"daemon_unreachable","hint":raw[:200] or "no answer from the K2 daemon"}}
e=v.get("error")
if not isinstance(e, dict): e={"code": e or "error", "hint": v.get("hint", "")}
print(json.dumps({"error": {"code": e.get("code"), "hint": e.get("hint", "")}}))' >&2
        case "$_CP_STATUS" in 400) exit 2 ;; 404) exit 1 ;; *) exit 3 ;; esac
    fi
    if [ "$as_json" = true ]; then printf '%s\n' "$_CP_BODY"; return 0; fi
    printf '%s' "$_CP_BODY" | K2_DN_WHAT="$what" python3 -c 'import json,os,sys
v=json.load(sys.stdin)
w=os.environ["K2_DN_WHAT"]
if w == "cluster":
    c=v.get("cluster") or {}
    print("cluster %s on port %s (%s, %s)" % (c.get("label"), c.get("port"), c.get("unit"), c.get("state")))
    if c.get("walSpool"):
        print("WAL archive: %s (a backup ships and prunes it)" % c["walSpool"])
    print("next: k2 db create --cluster %s --name <db>" % (c.get("name")))
elif w == "restart":
    print("restarted %s" % v.get("cluster"))
elif w == "pitr-basebackup":
    b = v.get("backup") or {}
    print("base backup %s of %s: %s (WAL %s..%s)" % (b.get("stamp"), v.get("cluster"), b.get("dir"), b.get("startWal"), b.get("endWal")))
    if b.get("pruned"):
        print("removed (older than the newest %s): %s" % (b.get("kept"), ", ".join(b["pruned"])))
elif w == "pitr-backups":
    o = v.get("onBox") or {}
    r = v.get("recorded") or {}
    wal = o.get("wal") or {}
    print("%s  WAL archive %s" % (v.get("cluster"), "on" if o.get("walArchive") else "off"))
    for b in o.get("baseBackups") or []:
        if b.get("complete"):
            print("  base %s  ended %s  %s bytes" % (b.get("stamp"), b.get("endedAt"), b.get("bytes")))
        else:
            print("  base %s  unfinished (removed at the next backup)" % b.get("stamp"))
    if not o.get("baseBackups"):
        print("  no base backups yet")
    print("  WAL      %s files, %s..%s, newest archived %s" % (wal.get("count"), wal.get("first"), wal.get("last"), wal.get("newestAt")))
    if wal.get("gap"):
        print("  GAP      segment %s is missing: a restore cannot pass it" % wal["gap"])
    if o.get("restorableFrom"):
        print("restorable from %s to %s (UTC)" % (o.get("restorableFrom"), o.get("restorableTo")))
    else:
        print("not restorable yet (a base backup and the WAL after it are needed)")
    print("last base backup: %s%s" % (r.get("lastBasebackupAt") or "never", "" if r.get("lastBasebackupOk") in (None, True) else " (FAILED: %s)" % r.get("lastBasebackupNote")))
    print("last drill: %s%s" % (r.get("lastDrillAt") or "never", "" if r.get("lastDrillOk") in (None, True) else " (FAILED)"))
    if r.get("drillWarning"):
        print("warning: %s" % r["drillWarning"])
elif w == "pitr-restore":
    print("restored %s to %s UTC as %s (port %s), from base backup %s" % (v.get("restoredFrom"), v.get("target"), v.get("cluster"), v.get("port"), v.get("baseBackup")))
    print("next: %s" % v.get("next"))
elif w == "pitr-drill":
    print("drill of %s to %s UTC: %s" % (v.get("cluster"), v.get("target"), "PASS" if v.get("ok") else "FAIL"))
    m = v.get("markers")
    if m is not None:
        print("  markers  before the moment: %s, after it: %s" % ("present" if m.get("before") else "MISSING", "PRESENT" if m.get("after") else "absent"))
    for d in v.get("databases") or []:
        line = "  %s  %s tables, %s rows" % (d.get("database"), d.get("tables"), d.get("rows"))
        if "rowsMatch" in d:
            line += ", rows match the moment" if d["rowsMatch"] else ", ROWS DIFFER"
        print(line)
        for x in d.get("diffs") or []:
            print("    %s: %s at the moment, %s restored" % (x.get("table"), x.get("atTheMoment"), x.get("restored")))
    for d in v.get("missingDatabases") or []:
        print("  MISSING database %s" % d)
    print("  storage  %s" % v.get("storageCheck"))
    print("  drill cluster %s %s" % (v.get("drillCluster"), "removed" if v.get("dropped") else "NOT removed"))
    if v.get("hint"):
        print("hint: %s" % v["hint"])
    if not v.get("ok"):
        sys.exit(1)
elif w == "pitr-switch":
    if v.get("needsConfirm"):
        print("switch %s: %s -> %s (%s)" % (v.get("db"), v.get("from"), v.get("to"), v.get("kind")))
        print("moment: %s UTC" % v.get("moment"))
        print("lost: %s" % v.get("lost"))
        for a in v.get("apps") or []:
            print("App %s (%s) is connected again on %s and re-hosted" % (a.get("app"), a.get("as"), v.get("to")))
        sys.exit(0)
    print("switched %s: %s -> %s (%s; data as at %s UTC)" % (v.get("db"), v.get("from"), v.get("to"), v.get("kind"), v.get("moment")))
    for a in v.get("apps") or []:
        if a.get("ok"):
            print("  App %s (%s): connected on the new cluster" % (a.get("app"), a.get("as")))
        else:
            print("  App %s (%s): FAILED %s: %s" % (a.get("app"), a.get("as"), a.get("error"), a.get("hint")))
    print("  logins set: %s" % ", ".join(v.get("loginsSet") or []))
    if v.get("loginsNotSet"):
        print("  logins NOT set (no secret K2 holds): %s" % ", ".join(v["loginsNotSet"]))
    arc = v.get("archive")
    if arc:
        print("  archive: %s" % json.dumps(arc))
    print("rollback: %s" % v.get("rollback"))
    if not v.get("ok"):
        sys.exit(1)
elif w == "pitr-drop":
    d = v.get("dropped") or {}
    print("removed %s/%s (restored from %s)" % (d.get("major"), d.get("name"), d.get("from")) if d.get("dropped") else "nothing to remove")
elif w == "archive":
    state = "on" if v.get("walArchive") else "off"
    if not v.get("changed"):
        print("WAL archiving on %s is already %s (nothing changed)" % (v.get("cluster"), state))
    else:
        print("WAL archiving on %s is now %s%s" % (v.get("cluster"), state, " (restarted)" if v.get("restarted") else " (applies when it next starts)"))
    if v.get("walArchive"):
        print("spool: %s (a backup ships and prunes it)" % v.get("walSpool"))
    elif v.get("walSpoolKept"):
        print("spool kept: %s (nothing in it was removed)" % v.get("walSpool"))
else:
    print("created %s in %s" % (v.get("name"), v.get("cluster") or "?"))
    if v.get("existing"):
        print("(already there: same --id or name)")
    if v.get("dsn"):
        print("dsn: %s" % v.get("dsn"))
    if v.get("dsnHint"):
        print("no password shown; %s" % v["dsnHint"])'
}

# ── k2 db browse / request-read / requests (0.46.17) ──────────────────
# Another workspace's database, read-only, on a card. browse (GET
# /cli/db/browse) names every database on the server: name, id, owner
# workspace, the Apps that use it and what you hold, never a DSN. request-read
# (POST /cli/db/request-read) files the db.read permission card; Allow is
# `k2 db grant <you> --db <it> --level read`. requests lists those asks (GET
# /cli/permission/status?action=db.read). `k2 app db connect <app>
# --read-only` posts the same ask with connect: once you read it, the answer
# is your read-only DSN (no password). Exit: 0 done (or the card is up; 2 for
# connect --read-only, as connect's held), 2 usage, 3 refused, 4 not found.

# A refused db read call (_CP_STATUS/_CP_BODY): the error line, the exit.
_db_read_fail() {
    printf '%s' "$_CP_BODY" | python3 -c 'import json,sys
raw=sys.stdin.read()
try: v=json.loads(raw)
except Exception: v={"error":{"code":"daemon_unreachable","hint":raw[:200] or "no answer from the K2 daemon"}}
e=v.get("error") if isinstance(v, dict) else None
if not isinstance(e, dict): e={"code": e or "error", "hint": (v.get("hint") or v.get("message") or "") if isinstance(v, dict) else ""}
print(json.dumps({"error": {"code": e.get("code"), "hint": e.get("hint", "")}}))' >&2
    case "$_CP_STATUS" in 400) exit 2 ;; 404) exit 4 ;; *) exit 3 ;; esac
}

# A value flag's value, or a usage error (help never acts; a flag at the
# end of the line is never a value).
_db_read_value() {
    if [ $# -lt 2 ] || [ -z "${2:-}" ] || [ "${2:0:1}" = "-" ]; then
        _db_err "usage" "$1 needs a value (k2 db --help)"
        exit 2
    fi
}

_db_browse() {
    local as_json="$1" app="$2" q=""
    [ -n "$app" ] && q="app=$(urlencode "$app")"
    _compute_split "$(_compute_send GET /cli/db/browse "$q")"
    [ "$_CP_STATUS" = 200 ] || _db_read_fail
    if [ "$as_json" = true ]; then printf '%s\n' "$_CP_BODY"; return 0; fi
    printf '%s' "$_CP_BODY" | python3 -c 'import json,sys
v=json.load(sys.stdin)
rows=v.get("databases") or []
print("%s database(s) on this server" % len(rows))
for r in rows:
    print("  %-30s owner %-22s apps %-22s you %s" % (r.get("name"), r.get("owner"), ", ".join(r.get("apps") or []) or "-", r.get("yours") or "-"))
if v.get("hint"):
    print(v["hint"])'
}

# POST /cli/db/request-read <body>; $3: the exit when a card is up.
_db_read_post() {
    local as_json="$1" body="$2" held_exit="${3:-0}"
    _compute_split "$(_compute_send POST /cli/db/request-read "$body")"
    [ "$_CP_STATUS" = 200 ] || _db_read_fail
    local st
    st="$(printf '%s' "$_CP_BODY" | python3 -c 'import json,sys; print(json.load(sys.stdin).get("status") or "")')"
    if [ "$as_json" = true ]; then
        printf '%s\n' "$_CP_BODY"
    else
        printf '%s' "$_CP_BODY" | python3 -c 'import json,sys
v=json.load(sys.stdin)
st=v.get("status")
if st in ("pending", "already_pending"):
    head = "Card %s raised on your Thread" % v.get("id") if st == "pending" else "Card %s is already waiting on your Thread (nothing new was asked)" % v.get("id")
    print("%s%s: they answer it there (desktop, phone or web); you get one [permission:%s] turn with the answer." % (head, " (" + v["addr"] + ")" if v.get("addr") else "", v.get("id")))
    if v.get("text"):
        print("Card: %s" % v["text"])
    to=", ".join(x.get("login") for x in v.get("routedTo") or [] if x.get("login"))
    print("Asks: %s" % (to or v.get("approvers") or "an owner or admin"))
    if v.get("next"):
        print("Next: %s" % v["next"])
elif st == "dry_run":
    print("Would ask: %s" % v.get("text"))
    print("Asks: %s" % (", ".join(x.get("login") for x in v.get("routedTo") or [] if x.get("login")) or v.get("approvers")))
elif st == "read_only":
    print(v.get("dsn") or "")
    if v.get("dsnHint"):
        print("read-only; %s" % v["dsnHint"], file=sys.stderr)
else:
    print(v.get("text") or json.dumps(v))'
    fi
    case "$st" in pending|already_pending) return "$held_exit" ;; esac
    return 0
}

# k2 db request-read --db <name|id> | --app <app> [--db <name>] [--why "…"] [--assign <login>] [--dry-run] [--json]
_db_request_read() {
    local as_json=false db="" app="" why="" assign="" dry=""
    while [ $# -gt 0 ]; do
        case "$1" in
            --json) as_json=true; shift ;;
            --db|--app|--why|--assign|--to)
                _db_read_value "$@"
                case "$1" in --db) db="$2" ;; --app) app="$2" ;; --why) why="$2" ;; *) assign="$2" ;; esac
                shift 2 ;;
            --db=*) db="${1#*=}"; shift ;;
            --app=*) app="${1#*=}"; shift ;;
            --why=*) why="${1#*=}"; shift ;;
            --assign=*|--to=*) assign="${1#*=}"; shift ;;
            --dry-run) dry=1; shift ;;
            *) _db_err "usage" "unexpected '$1': k2 db request-read --db <name> | --app <app> [--why \"…\"] [--assign <login>]"; exit 2 ;;
        esac
    done
    if [ -z "$db" ] && [ -z "$app" ]; then
        _db_err "usage" "name the database: --db <name> (k2 db browse lists them), or --app <app> for the one an App uses"
        exit 2
    fi
    _db_read_post "$as_json" "$(_compute_json K2_CJ_db="$db" K2_CJ_app="$app" K2_CJ_why="$why" K2_CJ_assign="$assign" K2_CJ_dryRun_b="$dry")" 0
}

# k2 db requests [--json]: this agent's db.read asks, newest first.
_db_requests() {
    local as_json=false
    while [ $# -gt 0 ]; do
        case "$1" in
            --json) as_json=true; shift ;;
            *) _db_err "usage" "unexpected '$1': k2 db requests [--json]"; exit 2 ;;
        esac
    done
    _compute_split "$(_compute_send GET /cli/permission/status "action=db.read")"
    if [ "$_CP_STATUS" = 404 ]; then
        _db_err "permission_cards_off" "no card asks to show: permission cards are off for this agent (k2 db request-read says who turns them on)"
        exit 3
    fi
    [ "$_CP_STATUS" = 200 ] || _db_read_fail
    if [ "$as_json" = true ]; then printf '%s\n' "$_CP_BODY"; return 0; fi
    printf '%s' "$_CP_BODY" | python3 -c 'import json,sys
rows=json.load(sys.stdin).get("requests") or []
if not rows:
    print("no read access asked for yet (k2 db request-read --db <name>)")
for r in rows:
    db=(r.get("params") or {}).get("db", "?")
    tail=r.get("message") or r.get("reason") or ""
    print("  %-14s %-13s %-30s %s" % (r.get("id"), r.get("state"), db, tail))'
}

cmd_db() {
    if [ $# -eq 0 ] || _wants_help "$@"; then cmd_help_db; exit 0; fi
    if [ "$1" = "home" ]; then shift; _db_home "$@"; exit $?; fi
    _db_take_workspace_flags "$@"
    if [ ${#_db_ws_args[@]} -eq 0 ]; then cmd_help_db; exit 0; fi
    set -- "${_db_ws_args[@]}"
    local sub="$1"; shift
    local as_json=false health=false yes=false
    local client_id="" name="" out="" file="" dir=""
    case "$sub" in
        status)
            while [ $# -gt 0 ]; do
                case "$1" in
                    --json) as_json=true; shift ;;
                    --health) health=true; shift ;;
                    *) _db_err "usage" "unexpected '$1'"; exit 2 ;;
                esac
            done
            D_VERB="status" D_JSON="$as_json" D_HEALTH="$health" _db_py ;;
        enable)
            while [ $# -gt 0 ]; do case "$1" in --json) as_json=true; shift ;; *) _db_err "usage" "unexpected '$1'"; exit 2 ;; esac; done
            D_VERB="enable" D_JSON="$as_json" _db_py ;;
        disable)
            while [ $# -gt 0 ]; do case "$1" in --json) as_json=true; shift ;; *) _db_err "usage" "unexpected '$1'"; exit 2 ;; esac; done
            D_VERB="disable" D_JSON="$as_json" _db_py ;;
        uninstall)
            while [ $# -gt 0 ]; do case "$1" in --json) as_json=true; shift ;; *) _db_err "usage" "unexpected '$1'"; exit 2 ;; esac; done
            D_VERB="uninstall" D_JSON="$as_json" _db_py ;;
        doctor)
            while [ $# -gt 0 ]; do case "$1" in --json) as_json=true; shift ;; *) _db_err "usage" "unexpected '$1'"; exit 2 ;; esac; done
            D_VERB="doctor" D_JSON="$as_json" _db_py ;;
        versions-access)
            # "Allow this agent to manage Postgres versions" (db_upgrade,
            # 0201): the owner turns it on; the owner or an Admin turns it
            # off. Inside a K2 terminal this sends the passport, which the
            # daemon refuses (an agent never sets it, on or off).
            local action="${1:-}"
            shift 2>/dev/null || true
            while [ $# -gt 0 ]; do
                case "$1" in
                    --json) as_json=true; shift ;;
                    *) _db_err "usage" "k2 db versions-access on|off [--workspace WS] [--json]"; exit 2 ;;
                esac
            done
            case "$action" in
                on|off) ;;
                *) _db_err "usage" "k2 db versions-access on|off [--workspace WS] [--json]"; exit 2 ;;
            esac
            local ws; ws="$(_compute_ws "")"
            _compute_call POST /cli/agent-access/set "$(_compute_json K2_CJ_workspace="$ws" K2_CJ_toggle=db_upgrade K2_CJ_value_b="$([ "$action" = on ] && echo 1 || echo 0)")" tcp
            if $as_json; then printf '%s\n' "$_CP_BODY"; exit 0; fi
            printf '%s' "$_CP_BODY" | python3 -c 'import json,sys
v=json.load(sys.stdin)
on=v["agentsCanUpgradePostgres"]
print("Let this agent manage Postgres versions: %s for %s%s" % ("on" if on else "off", v["workspace"], " (check, move, roll back and create --major on its own and its Apps databases; each act is in Access Audit; deleting the old copy stays yours)" if on else ""))'
            ;;
        create)
            local access="" test=false major="" cluster=""
            while [ $# -gt 0 ]; do
                case "$1" in
                    --json) as_json=true; shift ;;
                    --id) _need_value "$@"; client_id="${2:-}"; shift 2 ;;
                    --name) _need_value "$@"; name="${2:-}"; shift 2 ;;
                    --db-access|--access) _need_value "$@"; access="${2:-}"; shift 2 ;;
                    --test) test=true; shift ;;
                    --major) _need_value "$@"; major="${2:-}"; shift 2 ;;
                    --major=*) major="${1#*=}"; shift ;;
                    --cluster) _need_value "$@"; cluster="${2:-}"; shift 2 ;;
                    --cluster=*) cluster="${1#*=}"; shift ;;
                    *) _db_err "usage" "unexpected '$1'"; exit 2 ;;
                esac
            done
            if [ -n "$cluster" ]; then
                if $test || [ -n "$access" ]; then
                    _db_err "usage" "k2 db create --cluster takes --name, --id and --major only (no --test, no --db-access)"
                    exit 2
                fi
                if [ -n "$major" ]; then
                    case "$major" in [1-9][0-9]) ;; *) _db_err "usage" "--major takes a Postgres major, e.g. 16 or 17"; exit 2 ;; esac
                fi
                _db_named_post "$(_compute_json K2_CJ_op=create-db K2_CJ_project="$(_compute_ws "")" K2_CJ_cluster="$cluster" K2_CJ_name="$name" K2_CJ_id="$client_id" K2_CJ_major_n="$major")" "$as_json" create-db
                exit $?
            fi
            if [ -n "$major" ]; then
                case "$major" in [1-9][0-9]) ;; *) _db_err "usage" "--major takes a Postgres major, e.g. 16 or 17"; exit 2 ;; esac
            fi
            if [ -n "$access" ]; then
                case "$access" in off|read|write) ;; *) _db_err "usage" "--db-access must be off, read, or write"; exit 2 ;; esac
            fi
            if $test && [ -n "$name" ]; then
                _db_err "usage" "k2 db create --test does not take --name"
                exit 2
            fi
            D_VERB="create" D_JSON="$as_json" D_ID="$client_id" D_NAME="$name" D_ACCESS="$access" D_TEST="$test" D_MAJOR="$major" _db_py ;;
        upgrade)
            # `k2 db upgrade` (0.46.3): move a database to a newer Postgres
            # major by copy; the old copy is kept 14 days. 0.46.4: --live
            # (logical replication while it serves), --switch, --abort,
            # --prepare-live <major>, --status. POST/GET /cli/db/upgrade.
            # Exit 0 done, 3 refused, 1 failed.
            local u_db="" u_app="" u_all=false u_to="" u_check=false u_rb=false u_yes=false u_forget=false
            local u_force=false u_now=false u_adopted=false u_ack=false u_wait=true u_allws=false
            local u_live=false u_switch=false u_abort=false u_prep="" u_rif=false u_status=false
            while [ $# -gt 0 ]; do
                case "$1" in
                    --json) as_json=true; shift ;;
                    --app) _need_value "$@"; u_app="${2:-}"; shift 2 ;;
                    --all) u_all=true; shift ;;
                    --all-workspace-dbs) u_allws=true; shift ;;
                    --to) _need_value "$@"; u_to="${2:-}"; shift 2 ;;
                    --to=*) u_to="${1#*=}"; shift ;;
                    --check) u_check=true; shift ;;
                    --rollback) u_rb=true; shift ;;
                    --yes) u_yes=true; shift ;;
                    --forget-old) u_forget=true; shift ;;
                    --force-now) u_force=true; shift ;;
                    --now) u_now=true; shift ;;
                    --allow-adopted) u_adopted=true; shift ;;
                    --acknowledge-failed) u_ack=true; shift ;;
                    --no-wait) u_wait=false; shift ;;
                    --live) u_live=true; shift ;;
                    --switch) u_switch=true; shift ;;
                    --abort) u_abort=true; shift ;;
                    --prepare-live) _need_value "$@"; u_prep="${2:-}"; shift 2 ;;
                    --prepare-live=*) u_prep="${1#*=}"; shift ;;
                    --replica-identity-full) u_rif=true; shift ;;
                    --status) u_status=true; shift ;;
                    -*) _db_err "usage" "unexpected '$1'"; exit 2 ;;
                    *) [ -z "$u_db" ] || { _db_err "usage" "one database"; exit 2; }; u_db="$1"; shift ;;
                esac
            done
            if [ -n "$u_to" ]; then
                case "$u_to" in [1-9][0-9]) ;; *) _db_err "usage" "--to takes a Postgres major, e.g. 17"; exit 2 ;; esac
            fi
            if [ -n "$u_prep" ]; then
                case "$u_prep" in [1-9][0-9]) ;; *) _db_err "usage" "--prepare-live takes a Postgres major, e.g. 16"; exit 2 ;; esac
            fi
            # --status: the database's live run and its latest moves (read-only).
            if $u_status; then
                [ -n "$u_db" ] || { _db_err "usage" "k2 db upgrade <db> --status"; exit 2; }
                _compute_split "$(_compute_send GET "/cli/db/upgrade?db=$(urlencode "$u_db")" "")"
                [ "$_CP_STATUS" = "200" ] || _compute_fail "$_CP_STATUS" "$_CP_BODY"
                if $as_json; then printf '%s\n' "$_CP_BODY"; exit 0; fi
                printf '%s' "$_CP_BODY" | python3 -c 'import json,sys
v=json.load(sys.stdin)
for r in v.get("live") or []:
    t=r.get("tables") or {}
    lag=r.get("lagBytes")
    print("live %s: Postgres %s → %s, %s; tables %s/%s; lag %s; WAL %s" % (r["db"], r["from"], r["to"], r["state"], t.get("ready"), t.get("total"),
          "-" if lag is None else "%d MiB" % (lag >> 20), r.get("walStatus") or "-"))
    if r.get("lastError"): print("  " + r["lastError"])
    if r["state"] == "streaming": print("  ready: k2 db upgrade %s --switch (or --abort)" % r["db"])
for m in (v.get("moves") or [])[:3]:
    print("%s %s %s → %s: %s (%s)%s" % (m.get("kind", "move"), m.get("method", "copy"), m.get("from"), m.get("to"), m.get("state"), m.get("step"),
          ("  " + m["lastError"]) if m.get("lastError") else ""))
if not (v.get("live") or v.get("moves")): print("no moves and no live move for this database")'
                exit 0
            fi
            local u_body
            u_body="$(_compute_json K2_CJ_db="$u_db" K2_CJ_app="$u_app" K2_CJ_all_b="$($u_all && echo 1)" \
                K2_CJ_to_n="$u_to" K2_CJ_check_b="$($u_check && echo 1)" K2_CJ_rollback_b="$($u_rb && echo 1)" \
                K2_CJ_yes_b="$($u_yes && echo 1)" K2_CJ_forgetOld_b="$($u_forget && echo 1)" K2_CJ_forceNow_b="$($u_force && echo 1)" \
                K2_CJ_now_b="$($u_now && echo 1)" K2_CJ_allowAdopted_b="$($u_adopted && echo 1)" \
                K2_CJ_acknowledgeFailed_b="$($u_ack && echo 1)" K2_CJ_allWorkspaceDbs_b="$($u_allws && echo 1)" \
                K2_CJ_live_b="$($u_live && echo 1)" K2_CJ_switch_b="$($u_switch && echo 1)" K2_CJ_abort_b="$($u_abort && echo 1)" \
                K2_CJ_prepareLive_n="$u_prep" K2_CJ_replicaIdentityFull_b="$($u_rif && echo 1)")"
            _compute_split "$(K2_CP_MAX_TIME=900 _compute_send POST /cli/db/upgrade "$u_body")"
            if [ "$_CP_STATUS" != "200" ]; then
                printf '%s' "$_CP_BODY" | python3 -c 'import json,sys
raw=sys.stdin.read()
try: v=json.loads(raw)
except Exception: v={"error":"daemon_unreachable","hint":raw[:200] or "no answer from the K2 daemon"}
print(json.dumps({"error": v.get("error"), "hint": v.get("hint", "")}))' >&2
                case "$_CP_STATUS" in 400) exit 2 ;; *) exit 3 ;; esac
            fi
            if $as_json && { ! $u_wait || $u_check || $u_rb || $u_forget || $u_ack || $u_abort || [ -n "$u_prep" ] || { $u_live && ! $u_check; }; }; then printf '%s\n' "$_CP_BODY"; exit 0; fi
            # A live run started, aborted, or a cluster prepared: one answer.
            if { $u_live && ! $u_check; } || $u_abort || [ -n "$u_prep" ]; then
                printf '%s' "$_CP_BODY" | python3 -c 'import json,sys
v=json.load(sys.stdin)
r=v.get("live")
if r:
    print("live move of %s: Postgres %s → %s, %s" % (r["db"], r["from"], r["to"], r["state"]))
    if r["state"] in ("syncing", "streaming"):
        print("copying while it serves; schema changes wait until the switch (at most 7 days)")
        print("watch: k2 db upgrade %s --status; then k2 db upgrade %s --switch (or --abort)" % (r["db"], r["db"]))
    elif r.get("lastError"):
        print("  " + r["lastError"])
else:
    print("Postgres %s: wal_level %s%s" % (v.get("major"), v.get("walLevel"), " (restarted once)" if v.get("restarted") else " (nothing restarted)"))'
                exit 0
            fi
            if $u_check || $u_rb || $u_forget || $u_ack; then
                printf '%s' "$_CP_BODY" | python3 -c 'import json,sys
v=json.load(sys.stdin)
mark={"ok":"ok    ","warn":"warn  ","refuse":"REFUSE"}
refused=False
for r in v.get("check", []):
    if "error" in r:
        print("%s: %s" % (r.get("db"), r["error"])); refused=True; continue
    print("%s: Postgres %s → %s (about %s–%s s pause)" % (r["db"], r["from"], r["to"], r["pauseSecs"][0], r["pauseSecs"][1]))
    for l in r["lines"]:
        print("  %s %-10s %s%s" % (mark.get(l["level"], l["level"]), l["id"], l["text"], ("  — " + l["hint"]) if l.get("hint") else ""))
        refused = refused or l["level"] == "refuse"
if "check" not in v:
    print(json.dumps(v, indent=2))
sys.exit(3 if refused else 0)'
                exit $?
            fi
            # A move (or a live switch): watch it until it ends.
            local u_name="$u_db"
            [ -n "$u_name" ] || u_name="$(printf '%s' "$_CP_BODY" | python3 -c 'import json,sys; v=json.load(sys.stdin); print(v.get("switching") or v["started"][0])')"
            if ! $u_wait; then printf '%s\n' "$_CP_BODY"; exit 0; fi
            if $u_switch; then
                echo "switching $u_name (writes pause a few seconds; the old copy stays 14 days)" >&2
            else
                echo "moving $u_name (the old copy stays 14 days; k2 db upgrade $u_name --rollback --yes)" >&2
            fi
            local u_seen="" u_out u_rc
            while true; do
                sleep 3
                _compute_split "$(_compute_send GET "/cli/db/upgrade?db=$(urlencode "$u_name")" "")"
                [ "$_CP_STATUS" = "200" ] || continue
                u_out="$(printf '%s' "$_CP_BODY" | U_SEEN="$u_seen" U_JSON="$as_json" python3 -c 'import json,os,sys
v=json.load(sys.stdin)
m=(v.get("moves") or [None])[0]
if not m: print("wait"); sys.exit(0)
step="%s/%s" % (m["step"], m["state"])
if step != os.environ["U_SEEN"] and os.environ["U_JSON"] != "true":
    print("  " + step, file=sys.stderr)
end=m["state"] in ("succeeded","aborted","rolled_back","failed")
if end:
    if os.environ["U_JSON"] == "true": print(json.dumps(m), file=sys.stderr)
    else:
        if m.get("lastError"): print("  " + m["lastError"], file=sys.stderr)
        for w in m.get("warnings", []): print("  warn: " + w, file=sys.stderr)
        for d in m.get("diff", [])[:20]: print("  diff: " + d, file=sys.stderr)
    print("end:" + m["state"])
else:
    print("seen:" + step)')"
                case "$u_out" in
                    end:succeeded) exit 0 ;;
                    end:aborted|end:rolled_back) exit 3 ;;
                    end:*) exit 1 ;;
                    seen:*) u_seen="${u_out#seen:}" ;;
                esac
            done ;;
        clusters)
            while [ $# -gt 0 ]; do case "$1" in --json) as_json=true; shift ;; --health) health=true; shift ;; *) _db_err "usage" "unexpected '$1'"; exit 2 ;; esac; done
            D_VERB="clusters" D_JSON="$as_json" D_HEALTH="$health" _db_py ;;
        cluster)
            # Named clusters (0.46.11, prd-named-pg-clusters-v1): POST
            # /cli/db/clusters over the cell socket (an agent's switch is
            # checked as local there) or the owner token.
            local c_op="${1:-}"; shift 2>/dev/null || true
            local c_major="" c_name="" c_port="" c_wal=""
            case "$c_op" in
                create)
                    c_major="${1:-}"; shift 2>/dev/null || true
                    while [ $# -gt 0 ]; do
                        case "$1" in
                            --json) as_json=true; shift ;;
                            --name) _need_value "$@"; c_name="${2:-}"; shift 2 ;;
                            --name=*) c_name="${1#*=}"; shift ;;
                            --port) _need_value "$@"; c_port="${2:-}"; shift 2 ;;
                            --port=*) c_port="${1#*=}"; shift ;;
                            --wal-archive) c_wal=1; shift ;;
                            *) _db_err "usage" "unexpected '$1' — k2 db cluster create <major> --name <name> [--port <port>] [--wal-archive]"; exit 2 ;;
                        esac
                    done
                    case "$c_major" in [1-9][0-9]) ;; *) _db_err "usage" "k2 db cluster create <major> --name <name> (e.g. k2 db cluster create 17 --name feedback)"; exit 2 ;; esac
                    [ -n "$c_name" ] || { _db_err "usage" "k2 db cluster create <major> --name <name>"; exit 2; }
                    if [ -n "$c_port" ]; then case "$c_port" in 54[3-4][0-9]) ;; *) _db_err "usage" "--port takes a port in 5433-5449"; exit 2 ;; esac; fi
                    _db_named_post "$(_compute_json K2_CJ_op=create K2_CJ_project="$(_compute_ws "")" K2_CJ_major_n="$c_major" K2_CJ_name="$c_name" K2_CJ_port_n="$c_port" K2_CJ_walArchive_b="$c_wal")" "$as_json" cluster ;;
                restart)
                    c_name="${1:-}"; shift 2>/dev/null || true
                    while [ $# -gt 0 ]; do case "$1" in --json) as_json=true; shift ;; *) _db_err "usage" "unexpected '$1'"; exit 2 ;; esac; done
                    [ -n "$c_name" ] || { _db_err "usage" "k2 db cluster restart <name>"; exit 2; }
                    _db_named_post "$(_compute_json K2_CJ_op=restart K2_CJ_project="$(_compute_ws "")" K2_CJ_name="$c_name")" "$as_json" restart ;;
                archive)
                    # 0.46.17: POST /cli/db/clusters/archive (POST only).
                    c_name="${1:-}"; shift 2>/dev/null || true
                    local c_state="${1:-}"; shift 2>/dev/null || true
                    while [ $# -gt 0 ]; do case "$1" in --json) as_json=true; shift ;; *) _db_err "usage" "unexpected '$1' — k2 db cluster archive <name> on|off"; exit 2 ;; esac; done
                    case "$c_name" in ""|-*) _db_err "usage" "k2 db cluster archive <name> on|off"; exit 2 ;; esac
                    case "$c_state" in on|off) ;; *) _db_err "usage" "k2 db cluster archive <name> on|off (got '${c_state}')"; exit 2 ;; esac
                    _db_named_post "$(_compute_json K2_CJ_project="$(_compute_ws "")" K2_CJ_name="$c_name" K2_CJ_archive="$c_state")" "$as_json" archive /cli/db/clusters/archive ;;
                # Point-in-time restore (prd-app-supabase-compat-v1 §11.1;
                # root helper protocol 19): POST /cli/db/clusters {op}.
                basebackup|backups)
                    c_name="${1:-}"; shift 2>/dev/null || true
                    while [ $# -gt 0 ]; do case "$1" in --json) as_json=true; shift ;; *) _db_err "usage" "unexpected '$1' — k2 db cluster $c_op <name>"; exit 2 ;; esac; done
                    case "$c_name" in ""|-*) _db_err "usage" "k2 db cluster $c_op <name>"; exit 2 ;; esac
                    _db_named_post "$(_compute_json K2_CJ_op="$c_op" K2_CJ_project="$(_compute_ws "")" K2_CJ_name="$c_name")" "$as_json" "pitr-$c_op" /cli/db/clusters 21900 ;;
                restore|restore-drill)
                    c_name="${1:-}"; shift 2>/dev/null || true
                    local c_to="" c_as=""
                    while [ $# -gt 0 ]; do
                        case "$1" in
                            --json) as_json=true; shift ;;
                            --to) _need_value "$@"; c_to="${2:-}"; shift 2 ;;
                            --to=*) c_to="${1#*=}"; shift ;;
                            --as) _need_value "$@"; c_as="${2:-}"; shift 2 ;;
                            --as=*) c_as="${1#*=}"; shift ;;
                            *) _db_err "usage" "unexpected '$1' — k2 db cluster restore <name> --to <time> --as <new-name> | k2 db cluster restore-drill <name> [--to <time>]"; exit 2 ;;
                        esac
                    done
                    case "$c_name" in ""|-*) _db_err "usage" "k2 db cluster $c_op <name>"; exit 2 ;; esac
                    if [ "$c_op" = restore ]; then
                        [ -n "$c_to" ] && [ -n "$c_as" ] || { _db_err "usage" "k2 db cluster restore <name> --to <time> --as <new-name> (a new cluster beside the old one; never in place)"; exit 2; }
                        _db_named_post "$(_compute_json K2_CJ_op=restore K2_CJ_project="$(_compute_ws "")" K2_CJ_name="$c_name" K2_CJ_to="$c_to" K2_CJ_as="$c_as")" "$as_json" pitr-restore /cli/db/clusters 21900
                    else
                        [ -z "$c_as" ] || { _db_err "usage" "restore-drill takes no --as (the drill cluster is <name>_drill, removed after)"; exit 2; }
                        _db_named_post "$(_compute_json K2_CJ_op=restore-drill K2_CJ_project="$(_compute_ws "")" K2_CJ_name="$c_name" K2_CJ_to="$c_to")" "$as_json" pitr-drill /cli/db/clusters 21900
                    fi ;;
                switch)
                    # POST /cli/db/clusters {op: switch, db, to, yes}: shows the
                    # moment and what is lost; nothing changes without --yes
                    # (or a person typing the database's name at the prompt).
                    local s_db="${1:-}"; shift 2>/dev/null || true
                    local s_to="" s_yes=""
                    while [ $# -gt 0 ]; do
                        case "$1" in
                            --json) as_json=true; shift ;;
                            --to) _need_value "$@"; s_to="${2:-}"; shift 2 ;;
                            --to=*) s_to="${1#*=}"; shift ;;
                            --yes) s_yes=1; shift ;;
                            *) _db_err "usage" "unexpected '$1' — k2 db cluster switch <db> --to <cluster> [--yes]"; exit 2 ;;
                        esac
                    done
                    case "$s_db" in ""|-*) _db_err "usage" "k2 db cluster switch <db> --to <cluster> [--yes]"; exit 2 ;; esac
                    [ -n "$s_to" ] || { _db_err "usage" "k2 db cluster switch <db> --to <cluster> [--yes]"; exit 2; }
                    if [ -z "$s_yes" ]; then
                        _db_named_post "$(_compute_json K2_CJ_op=switch K2_CJ_project="$(_compute_ws "")" K2_CJ_db="$s_db" K2_CJ_to="$s_to")" "$as_json" pitr-switch
                        if [ -t 0 ] && [ -t 1 ] && [ "$as_json" != true ]; then
                            printf 'Type the database name (%s) to switch it: ' "$s_db" >&2
                            local s_typed=""; read -r s_typed || true
                            [ "$s_typed" = "$s_db" ] || { _db_err "not_confirmed" "nothing changed"; exit 2; }
                        else
                            _db_err "confirm_needed" "nothing changed: read the moment and what is lost above, then run it again with --yes"; exit 2
                        fi
                    fi
                    _db_named_post "$(_compute_json K2_CJ_op=switch K2_CJ_project="$(_compute_ws "")" K2_CJ_db="$s_db" K2_CJ_to="$s_to" K2_CJ_yes_b=1)" "$as_json" pitr-switch /cli/db/clusters 3600 ;;
                drop-drill)
                    c_name="${1:-}"; shift 2>/dev/null || true
                    while [ $# -gt 0 ]; do
                        case "$1" in
                            --json) as_json=true; shift ;;
                            --major) _need_value "$@"; c_major="${2:-}"; shift 2 ;;
                            --major=*) c_major="${1#*=}"; shift ;;
                            *) _db_err "usage" "unexpected '$1' — k2 db cluster drop-drill <name> [--major <M>]"; exit 2 ;;
                        esac
                    done
                    case "$c_name" in ""|-*) _db_err "usage" "k2 db cluster drop-drill <name> [--major <M>]"; exit 2 ;; esac
                    if [ -n "$c_major" ]; then case "$c_major" in [1-9][0-9]) ;; *) _db_err "usage" "--major takes a Postgres major (e.g. 17)"; exit 2 ;; esac; fi
                    _db_named_post "$(_compute_json K2_CJ_op=drop-drill K2_CJ_project="$(_compute_ws "")" K2_CJ_name="$c_name" K2_CJ_major_n="$c_major")" "$as_json" pitr-drop ;;
                *) _db_err "usage" "k2 db cluster create <major> --name <name> [--port <port>] [--wal-archive] | k2 db cluster restart <name> | k2 db cluster archive <name> on|off | k2 db cluster basebackup|backups <name> | k2 db cluster restore <name> --to <time> --as <new> | k2 db cluster restore-drill <name> [--to <time>] | k2 db cluster drop-drill <name> | k2 db cluster switch <db> --to <cluster> [--yes]"; exit 2 ;;
            esac ;;
        default-major)
            local major="${1:-}"; shift || true
            while [ $# -gt 0 ]; do case "$1" in --json) as_json=true; shift ;; *) _db_err "usage" "unexpected '$1'"; exit 2 ;; esac; done
            case "$major" in [1-9][0-9]) ;; *) _db_err "usage" "k2 db default-major <major> (e.g. 17)"; exit 2 ;; esac
            D_VERB="default_major" D_JSON="$as_json" D_MAJOR="$major" _db_py ;;
        list)
            local all=false
            while [ $# -gt 0 ]; do case "$1" in --json) as_json=true; shift ;; --all) all=true; shift ;; *) _db_err "usage" "unexpected '$1'"; exit 2 ;; esac; done
            if $all; then _db_browse "$as_json" ""; return $?; fi
            D_VERB="list" D_JSON="$as_json" _db_py ;;
        browse)
            local b_app=""
            while [ $# -gt 0 ]; do
                case "$1" in
                    --json) as_json=true; shift ;;
                    --app) _db_read_value "$@"; b_app="$2"; shift 2 ;;
                    --app=*) b_app="${1#*=}"; shift ;;
                    *) _db_err "usage" "unexpected '$1': k2 db browse [--app <app>] [--json]"; exit 2 ;;
                esac
            done
            _db_browse "$as_json" "$b_app" ;;
        request-read) _db_request_read "$@"; return $? ;;
        requests) _db_requests "$@" ;;
        dsn|creds)
            # 0.46.11 (field report F1): no password unless --reveal.
            local test=false actor="" vref=false db_sel="" reveal=false ref_as=""
            while [ $# -gt 0 ]; do
                case "$1" in
                    --json) as_json=true; shift ;;
                    --test) test=true; shift ;;
                    --ref) vref=true; shift ;;
                    --reveal) reveal=true; shift ;;
                    --as) ref_as="${2:-}"; shift 2 || { _db_err "usage" "--as needs a name"; exit 2; } ;;
                    --as=*) ref_as="${1#*=}"; shift ;;
                    --actor) _need_value "$@"; actor="${2:-}"; shift 2 ;;
                    --db) _db_need_db_value "$@"; db_sel="$2"; shift 2 ;;
                    --db=*) db_sel="${1#*=}"; shift ;;
                    *) _db_err "usage" "unexpected '$1'"; exit 2 ;;
                esac
            done
            if [ -n "$actor" ] && [ "$actor" != "migrator" ]; then
                _db_err "usage" "--actor must be migrator"
                exit 2
            fi
            if $reveal && $vref; then
                _db_err "usage" "--ref keeps the DSN in the vault and prints its reference; --reveal prints the DSN. Pick one"
                exit 2
            fi
            D_VERB="dsn" D_JSON="$as_json" D_TEST="$test" D_ACTOR="$actor" D_REF="$vref" D_DB="$db_sel" D_REVEAL="$reveal" D_AS="$ref_as" _db_py ;;
        run)
            # 0.46.11 (F1): `k2 db run [--db X] [--test [--actor migrator]]
            # [--as NAME] -- <cmd…>`: the command gets the DSN as $NAME
            # (DATABASE_URL), never on argv or stdout (as k2 vault run).
            local test=false actor="" db_sel="" env_as="DATABASE_URL"
            while [ $# -gt 0 ]; do
                case "$1" in
                    --) shift; break ;;
                    --test) test=true; shift ;;
                    --actor) _need_value "$@"; actor="${2:-}"; shift 2 ;;
                    --db) _db_need_db_value "$@"; db_sel="$2"; shift 2 ;;
                    --db=*) db_sel="${1#*=}"; shift ;;
                    --as) _need_value "$@"; env_as="${2:-}"; shift 2 ;;
                    *) _db_err "usage" "k2 db run [--db <name>] [--test [--actor migrator]] [--as NAME] -- <command…> (unexpected '$1')"; exit 2 ;;
                esac
            done
            [ $# -gt 0 ] || { _db_err "usage" "k2 db run … -- <command…>: name the command after --"; exit 2; }
            if [[ ! "$env_as" =~ ^[A-Z_][A-Z0-9_]*$ ]]; then _db_err "usage" "--as takes an env name like DATABASE_URL"; exit 2; fi
            if [ -n "$actor" ] && [ "$actor" != "migrator" ]; then _db_err "usage" "--actor must be migrator"; exit 2; fi
            local _run_out _run_url
            _run_out="$(D_VERB="dsn" D_JSON=true D_TEST="$test" D_ACTOR="$actor" D_DB="$db_sel" D_REVEAL=true _db_py)" || exit $?
            _run_url="$(printf '%s' "$_run_out" | python3 -c 'import json,sys; print(json.load(sys.stdin).get("dsn") or "")')"
            [ -n "$_run_url" ] || { _db_err "engine" "the daemon answered no DSN"; exit 1; }
            export "${env_as}=${_run_url}"
            unset _run_out _run_url
            exec "$@" ;;
        migrate)
            # `--sql <file|-> --version V --name N` (gap T5): one migration
            # as SQL text (a CI step), instead of the folder's files.
            local db_sel="" sql_src="" mig_version="" mig_name=""
            while [ $# -gt 0 ]; do
                case "$1" in
                    --json) as_json=true; shift ;;
                    --dir) _need_value "$@"; dir="${2:-}"; shift 2 ;;
                    --db) _db_need_db_value "$@"; db_sel="$2"; shift 2 ;;
                    --db=*) db_sel="${1#*=}"; shift ;;
                    --sql) _need_value "$@"; sql_src="$2"; shift 2 ;;
                    --version) _need_value "$@"; mig_version="$2"; shift 2 ;;
                    --name) _need_value "$@"; mig_name="$2"; shift 2 ;;
                    *) _db_err "usage" "unexpected '$1'"; exit 2 ;;
                esac
            done
            if [ -z "$sql_src" ]; then
                if [ -n "$mig_version" ] || [ -n "$mig_name" ]; then
                    _db_err "usage" "--version and --name go with --sql <file|->"; exit 2
                fi
                D_VERB="migrate" D_JSON="$as_json" D_DIR="$dir" D_DB="$db_sel" _db_py
            else
                if [ -n "$dir" ]; then _db_err "usage" "--sql and --dir are two ways to migrate: give one"; exit 2; fi
                if [ -z "$mig_version" ] || [ -z "$mig_name" ]; then
                    _db_err "usage" "k2 db migrate --sql <file|-> --version <digits> --name <name> [--db <name>]"; exit 2
                fi
                local sql_tmp rc=0
                sql_tmp="$(mktemp "${TMPDIR:-/tmp}/k2-migrate.XXXXXX")" || exit 1
                if [ "$sql_src" = "-" ]; then
                    cat >"$sql_tmp" || rc=$?
                elif [ -f "$sql_src" ]; then
                    cat "$sql_src" >"$sql_tmp" || rc=$?
                else
                    rm -f "$sql_tmp"; _db_err "not_found" "no such file: $sql_src"; exit 2
                fi
                if [ "$rc" -ne 0 ]; then rm -f "$sql_tmp"; _db_err "usage" "could not read the SQL"; exit 1; fi
                D_VERB="migrate" D_JSON="$as_json" D_DB="$db_sel" D_SQL_FILE="$sql_tmp" D_VERSION="$mig_version" D_MIG_NAME="$mig_name" _db_py || rc=$?
                rm -f "$sql_tmp"
                exit "$rc"
            fi ;;
        dump)
            local db_sel=""
            while [ $# -gt 0 ]; do
                case "$1" in
                    --json) as_json=true; shift ;;
                    --out) _need_value "$@"; out="${2:-}"; shift 2 ;;
                    --db) _db_need_db_value "$@"; db_sel="$2"; shift 2 ;;
                    --db=*) db_sel="${1#*=}"; shift ;;
                    *) _db_err "usage" "unexpected '$1'"; exit 2 ;;
                esac
            done
            D_VERB="dump" D_JSON="$as_json" D_OUT="$out" D_DB="$db_sel" _db_py ;;
        restore)
            local db_sel=""
            file=""
            while [ $# -gt 0 ]; do
                case "$1" in
                    --json) as_json=true; shift ;;
                    --db) _db_need_db_value "$@"; db_sel="$2"; shift 2 ;;
                    --db=*) db_sel="${1#*=}"; shift ;;
                    -*) _db_err "usage" "unexpected '$1'"; exit 2 ;;
                    *) [ -z "$file" ] || { _db_err "usage" "unexpected '$1'"; exit 2; }; file="$1"; shift ;;
                esac
            done
            [ -n "$file" ] || { _db_err "usage" "k2 db restore <file> [--db <name>]"; exit 2; }
            D_VERB="restore" D_JSON="$as_json" D_FILE="$file" D_DB="$db_sel" _db_py ;;
        import)
            # `k2 db import supabase <dump> --db <name>` (prd-app-supabase-compat-v1
            # S2): a Supabase pg_dump -Fc, mapped and restored as the migrator.
            local kind="${1:-}" db_sel="" allow=false dry=false no_ledger=false
            shift 2>/dev/null || true
            file=""
            if [ "$kind" != "supabase" ]; then
                _db_err "usage" "k2 db import supabase <dump> --db <name> [--dry-run] [--allow-unresolved] [--no-schema-migrations] [--json]"; exit 2
            fi
            while [ $# -gt 0 ]; do
                case "$1" in
                    --json) as_json=true; shift ;;
                    --db) _db_need_db_value "$@"; db_sel="$2"; shift 2 ;;
                    --db=*) db_sel="${1#*=}"; shift ;;
                    --allow-unresolved) allow=true; shift ;;
                    --dry-run) dry=true; shift ;;
                    --no-schema-migrations) no_ledger=true; shift ;;
                    -*) _db_err "usage" "unexpected '$1'"; exit 2 ;;
                    *) [ -z "$file" ] || { _db_err "usage" "unexpected '$1'"; exit 2; }; file="$1"; shift ;;
                esac
            done
            if [ -z "$file" ] || [ -z "$db_sel" ]; then
                _db_err "usage" "k2 db import supabase <dump> --db <name>: the dump (workspace-relative, pg_dump -Fc) and a fresh database this workspace owns"; exit 2
            fi
            D_VERB="import-supabase" D_JSON="$as_json" D_FILE="$file" D_DB="$db_sel" D_ALLOW="$allow" D_DRY="$dry" D_NO_LEDGER="$no_ledger" _db_py ;;
        drop)
            local test=false db_sel=""
            while [ $# -gt 0 ]; do
                case "$1" in
                    --json) as_json=true; shift ;;
                    --yes) yes=true; shift ;;
                    --test) test=true; shift ;;
                    --db) _db_need_db_value "$@"; db_sel="$2"; shift 2 ;;
                    --db=*) db_sel="${1#*=}"; shift ;;
                    *) _db_err "usage" "unexpected '$1'"; exit 2 ;;
                esac
            done
            D_VERB="drop" D_JSON="$as_json" D_YES="$yes" D_TEST="$test" D_DB="$db_sel" _db_py ;;
        cap)
            # `k2 db cap [<n>|default] [--workspace WS]` (0.46.10): how many
            # ACTIVE databases a workspace (= its agent) may hold. Reading:
            # anyone who can read the workspace. Setting: the owner only
            # (owner token, outside an agent's K2 terminal); an agent's
            # passport is refused (exit 3): an agent never raises its own cap.
            local cap_val=""
            while [ $# -gt 0 ]; do
                case "$1" in
                    --json) as_json=true; shift ;;
                    -h|--help|help) cmd_help_db; exit 0 ;;
                    -*) _db_err "usage" "unexpected '$1'"; exit 2 ;;
                    *) [ -z "$cap_val" ] || { _db_err "usage" "k2 db cap [<n>|default] [--workspace WS]"; exit 2; }; cap_val="$1"; shift ;;
                esac
            done
            _db_cap "$cap_val" "$as_json" ;;
        grant)
            local grantee="" db_spec="" level="" manage=false
            local relations=()
            while [ $# -gt 0 ]; do
                case "$1" in
                    --json) as_json=true; shift ;;
                    --db) _need_value "$@"; db_spec="${2:-}"; shift 2 ;;
                    --level) _need_value "$@"; level="${2:-}"; shift 2 ;;
                    --manage) manage=true; shift ;;
                    --relation)
                        if [ $# -lt 2 ] || [ -z "${2:-}" ] || [ "${2:0:1}" = "-" ]; then
                            _db_err "usage" "--relation requires schema.name or a bare name"
                            exit 2
                        fi
                        relations+=("$2")
                        shift 2 ;;
                    --relation=*)
                        local rel="${1#*=}"
                        if [ -z "$rel" ]; then
                            _db_err "usage" "--relation requires schema.name or a bare name"
                            exit 2
                        fi
                        relations+=("$rel")
                        shift ;;
                    -*) _db_err "usage" "unexpected '$1'"; exit 2 ;;
                    *)
                        if [ -z "$grantee" ]; then grantee="$1"; shift
                        else _db_err "usage" "unexpected extra argument '$1'"; exit 2; fi ;;
                esac
            done
            [ -n "$grantee" ] || { _db_err "usage" "k2 db grant <workspace> --db … --level read|write [--relation schema.name …] [--manage]"; exit 2; }
            [ -n "$db_spec" ] || { _db_err "usage" "grant requires --db <id|name>"; exit 2; }
            [ -n "$level" ] || { _db_err "usage" "grant requires --level read|write"; exit 2; }
            case "$level" in read|write) ;; *) _db_err "usage" "--level must be read or write"; exit 2 ;; esac
            local relations_json
            relations_json=$(python3 -c 'import json,sys; print(json.dumps(sys.argv[1:]))' ${relations[@]+"${relations[@]}"})
            D_VERB="grant" D_JSON="$as_json" D_GRANTEE="$grantee" D_DB="$db_spec" D_LEVEL="$level" D_MANAGE="$manage" D_RELATIONS="$relations_json" _db_py ;;
        revoke)
            local grantee="" db_spec=""
            while [ $# -gt 0 ]; do
                case "$1" in
                    --json) as_json=true; shift ;;
                    --db) _need_value "$@"; db_spec="${2:-}"; shift 2 ;;
                    -*) _db_err "usage" "unexpected '$1'"; exit 2 ;;
                    *)
                        if [ -z "$grantee" ]; then grantee="$1"; shift
                        else _db_err "usage" "unexpected extra argument '$1'"; exit 2; fi ;;
                esac
            done
            [ -n "$grantee" ] || { _db_err "usage" "k2 db revoke <workspace> --db …"; exit 2; }
            [ -n "$db_spec" ] || { _db_err "usage" "revoke requires --db <id|name>"; exit 2; }
            D_VERB="revoke" D_JSON="$as_json" D_GRANTEE="$grantee" D_DB="$db_spec" _db_py ;;
        bind)
            local role="" db_spec=""
            while [ $# -gt 0 ]; do
                case "$1" in
                    --json) as_json=true; shift ;;
                    --role) _need_value "$@"; role="${2:-}"; shift 2 ;;
                    --db) _need_value "$@"; db_spec="${2:-}"; shift 2 ;;
                    *) _db_err "usage" "unexpected '$1'"; exit 2 ;;
                esac
            done
            [ -n "$role" ] || { _db_err "usage" "k2 db bind --role <pg_role>"; exit 2; }
            D_VERB="bind" D_JSON="$as_json" D_ROLE="$role" D_DB="$db_spec" _db_py ;;
        --help|-h) cmd_help_db; exit 0 ;;
        *) _db_err "usage" "unknown db command '$sub' — see k2 db --help"; exit 2 ;;
    esac
}

