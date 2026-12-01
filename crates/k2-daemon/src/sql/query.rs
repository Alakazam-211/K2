//! One guest statement for `POST /cli/db/query`.
//!
//! Parsed in-process with the PostgreSQL 17 grammar (`pg_query` 6.2.1)
//! before any user SQL is sent to psql. Only the guest doors go through
//! here (agents, migrators and Apps on a DSN never do), so the grammar is
//! one per binary whatever major a database lives on: 16's guest SQL
//! parses under 17 (the corpus test below), 17-only syntax sent to a 16
//! database gets the server's own syntax error, and 18-only syntax is
//! refused as unclassifiable until a crate with the 18 grammar exists
//! (prd-pg17-and-db-upgrade-v1 §8, V14/V15/V41).

use super::ops::OpsError;
use k2_core::product_name;

/// Fail the HTTP request at this many returned rows. The user text is not
/// given a LIMIT; a wrapper may fetch one past the cap to notice it.
pub const GUEST_ROW_CAP: usize = 5000;

/// Classified user statement. `sql` is the user text with one trailing
/// semicolon removed. Values are never spliced into it.
#[derive(Debug)]
pub struct GuestStmt {
    pub sql: String,
    pub read: bool,
    pub returns_rows: bool,
    /// The command tag's head for a write without RETURNING (`INSERT 0`,
    /// `UPDATE`, `DELETE`); empty otherwise.
    pub tag: &'static str,
    /// A RETURNING write whose own top-level WITH holds a data-modifying
    /// CTE: the cap wrapper with the user's CTEs moved up beside its own
    /// ([`hoisted_write_wrapper`]). `None` for every other statement.
    pub hoisted: Option<String>,
}

fn strip_one_semi(sql: &str) -> String {
    let t = sql.trim();
    t.strip_suffix(';')
        .map(str::trim_end)
        .unwrap_or(t)
        .to_string()
}

/// Every function and relation a statement names.
struct Names {
    functions: Vec<String>,
    tables: Vec<String>,
    /// INSERT / UPDATE / DELETE nodes anywhere in the tree (a top-level
    /// SELECT with a data-modifying CTE writes: it needs the write cap).
    writes: usize,
    /// MERGE anywhere (17 lets it sit in a WITH with RETURNING): refused.
    merge: bool,
    /// The relations INSERT / UPDATE / DELETE write, `schema.name`.
    write_targets: Vec<String>,
}

/// The `sval`s of a name list (`[{"node":{"String":{"sval":"k2"}}}, …]`)
/// joined with `.`.
fn dotted_name(list: &serde_json::Value) -> Option<String> {
    let parts: Vec<&str> = list
        .as_array()?
        .iter()
        .filter_map(|n| n.pointer("/node/String/sval").and_then(|s| s.as_str()))
        .collect();
    (!parts.is_empty()).then(|| parts.join("."))
}

/// Walk the WHOLE parse tree for function calls and relations.
/// `pg_query`'s own `functions()` / `tables()` follow a fixed list of node
/// kinds (SelectStmt, FuncCall, SubLink, JoinExpr, RangeFunction, …) and
/// never descend into `ARRAY[…]`, indirection, named arguments, window
/// clauses, ROWS FROM column lists or 17's SQL/JSON nodes (JSON_TABLE,
/// JSON_VALUE/QUERY/EXISTS, JSON_OBJECT, JSON_ARRAYAGG, JSON(), …), so a
/// `set_config` hidden there would slip past them (V15). The protobuf
/// types are `serde::Serialize`: every object with a `funcname` list is a
/// call (or a DDL name, refused anyway) and every object with a `relname`
/// is a RangeVar, wherever it sits. Collecting too much only refuses more.
fn collect_names(parsed: &pg_query::ParseResult) -> Result<Names, OpsError> {
    let tree = serde_json::to_value(&parsed.protobuf)
        .map_err(|_| OpsError::Usage("unclassifiable SQL".into()))?;
    let mut names = Names {
        functions: parsed.functions(),
        tables: parsed.tables(),
        writes: 0,
        merge: false,
        write_targets: Vec::new(),
    };
    let mut stack = vec![&tree];
    while let Some(v) = stack.pop() {
        match v {
            serde_json::Value::Object(m) => {
                // Node variants serialize externally tagged
                // (`{"node": {"DeleteStmt": {…}}}`).
                for k in ["InsertStmt", "UpdateStmt", "DeleteStmt"] {
                    if let Some(st) = m.get(k) {
                        names.writes += 1;
                        let rel = &st["relation"];
                        let schema = rel["schemaname"].as_str().unwrap_or("");
                        names.write_targets.push(format!("{schema}.{}", rel["relname"].as_str().unwrap_or("")));
                    }
                }
                if m.contains_key("MergeStmt") {
                    names.merge = true;
                }
                if let Some(n) = m.get("funcname").and_then(dotted_name) {
                    names.functions.push(n);
                }
                if let Some(rel) = m.get("relname").and_then(|r| r.as_str()) {
                    let schema = m
                        .get("schemaname")
                        .and_then(|s| s.as_str())
                        .filter(|s| !s.is_empty());
                    names.tables.push(match schema {
                        Some(s) => format!("{s}.{rel}"),
                        None => rel.to_string(),
                    });
                }
                stack.extend(m.values());
            }
            serde_json::Value::Array(a) => stack.extend(a.iter()),
            _ => {}
        }
    }
    Ok(names)
}

fn last_part_lower(name: &str) -> String {
    name.rsplit('.').next().unwrap_or(name).to_ascii_lowercase()
}

/// `set_config` (any schema) and the principal setters/clearers: a guest
/// must never move its own principal or actor. Nor run SQL given as text
/// (`query_to_xml('…')`, `ts_stat('…')`, dblink): the parse tree can't see
/// into a string, and the lane's session belongs to the migrator.
fn forbidden_fn(names: &Names) -> bool {
    names.functions.iter().any(|name| {
        let n = last_part_lower(name);
        matches!(n.as_str(), "set_config" | "set_principal" | "clear_principal")
            || super::ops::one_query::STRING_RUNNERS.contains(&n.as_str())
            || n.starts_with("dblink")
            // tablefunc (a trusted extension Supabase dumps carry).
            || n.starts_with("crosstab")
            || n == "connectby"
    })
}

/// K2's own tables (`_k2_migrations`, `_k2_store`) are sealed with row
/// security against guest sessions; refuse direct references up front so
/// the app gets a plain answer instead of an engine error.
fn touches_k2_internal(names: &Names) -> bool {
    names.tables.iter().any(|t| last_part_lower(t).starts_with("_k2_"))
}

/// The per-connection principal and actor locks. Grants already keep a
/// guest from writing them; refuse any reference up front too, so the
/// only way to read who is calling is `k2.skin_uid()` / `k2.actor*()`.
fn touches_session_lock(names: &Names) -> bool {
    names.tables.iter().any(|t| {
        let name = last_part_lower(t);
        name == "k2_actor_lock" || name == "k2_principal_lock" || name == "k2_claims_lock"
    })
}

fn select_has_into(sel: &pg_query::protobuf::SelectStmt) -> bool {
    sel.into_clause.is_some()
        || sel.larg.as_deref().is_some_and(select_has_into)
        || sel.rarg.as_deref().is_some_and(select_has_into)
}

/// The name guards every guest statement passes (and the hoisted wrapper
/// again, once it is put back together).
fn check_names(names: &Names) -> Result<(), OpsError> {
    if names.merge {
        return Err(OpsError::Usage("unclassifiable SQL (MERGE is not allowed)".into()));
    }
    if forbidden_fn(names) {
        return Err(OpsError::Usage(
            "set_config, k2.set_principal and functions that run SQL text are not allowed".into(),
        ));
    }
    // pg_catalog's views are the server's (UPDATE pg_settings sets a
    // setting): never a guest's to write, whatever the search_path.
    if names.write_targets.iter().any(|t| {
        let (schema, rel) = t.split_once('.').unwrap_or(("", t));
        let (schema, rel) = (schema.to_ascii_lowercase(), rel.to_ascii_lowercase());
        rel.starts_with("pg_") || matches!(schema.as_str(), "pg_catalog" | "information_schema")
    }) {
        return Err(OpsError::Usage("writing the server's catalog (pg_catalog, pg_settings) is not allowed".into()));
    }
    if touches_k2_internal(names) {
        return Err(OpsError::Usage(
            concat!(product_name!(), "'s own tables (_k2_*) are not available to apps").into(),
        ));
    }
    if touches_session_lock(names) {
        return Err(OpsError::Usage(
            concat!("the session locks are ", product_name!(), "'s; read them with k2.skin_uid() and k2.actor_info()").into(),
        ));
    }
    Ok(())
}

/// One SELECT / INSERT / UPDATE / DELETE, or WITH that ends in one of those.
/// Anything else is an error and must not be executed.
pub fn classify_guest_sql(sql: &str) -> Result<GuestStmt, OpsError> {
    let trimmed = sql.trim();
    if trimmed.is_empty() {
        return Err(OpsError::Usage("unclassifiable SQL".into()));
    }
    let parsed = match pg_query::parse(trimmed) {
        Ok(p) => p,
        Err(_) => return Err(OpsError::Usage("unclassifiable SQL".into())),
    };
    if parsed.protobuf.stmts.is_empty() {
        return Err(OpsError::Usage("unclassifiable SQL".into()));
    }
    if parsed.protobuf.stmts.len() != 1 {
        return Err(OpsError::Usage("one statement only".into()));
    }
    let names = collect_names(&parsed)?;
    check_names(&names)?;
    let node = parsed
        .protobuf
        .stmts[0]
        .stmt
        .as_ref()
        .and_then(|n| n.node.as_ref())
        .ok_or_else(|| OpsError::Usage("unclassifiable SQL".into()))?;
    let ty = parsed
        .statement_types()
        .into_iter()
        .next()
        .unwrap_or("");
    let tag = match node {
        pg_query::NodeEnum::InsertStmt(_) => "INSERT 0",
        pg_query::NodeEnum::UpdateStmt(_) => "UPDATE",
        pg_query::NodeEnum::DeleteStmt(_) => "DELETE",
        _ => "",
    };
    let (read, returns_rows) = match node {
        pg_query::NodeEnum::SelectStmt(sel) => {
            if select_has_into(sel) {
                return Err(OpsError::Usage("SELECT INTO is not allowed".into()));
            }
            // `WITH d AS (DELETE … RETURNING …) SELECT …` writes: it needs
            // the write cap, never the read one.
            (names.writes == 0, true)
        }
        pg_query::NodeEnum::InsertStmt(st) => (false, !st.returning_list.is_empty()),
        pg_query::NodeEnum::UpdateStmt(st) => (false, !st.returning_list.is_empty()),
        pg_query::NodeEnum::DeleteStmt(st) => (false, !st.returning_list.is_empty()),
        pg_query::NodeEnum::VariableSetStmt(_) => {
            return Err(OpsError::Usage("SET is not allowed".into()));
        }
        pg_query::NodeEnum::CopyStmt(_) => {
            return Err(OpsError::Usage("COPY is not allowed".into()));
        }
        pg_query::NodeEnum::DoStmt(_) => {
            return Err(OpsError::Usage("DO is not allowed".into()));
        }
        pg_query::NodeEnum::CallStmt(_) => {
            return Err(OpsError::Usage("CALL is not allowed".into()));
        }
        pg_query::NodeEnum::GrantStmt(_) | pg_query::NodeEnum::GrantRoleStmt(_) => {
            return Err(OpsError::Usage("GRANT is not allowed".into()));
        }
        pg_query::NodeEnum::ListenStmt(_) => {
            return Err(OpsError::Usage("LISTEN is not allowed".into()));
        }
        pg_query::NodeEnum::TransactionStmt(_) => {
            return Err(OpsError::Usage("BEGIN is not allowed".into()));
        }
        _ if ty.starts_with("Create") || ty.starts_with("Define") => {
            return Err(OpsError::Usage("CREATE is not allowed".into()));
        }
        _ => return Err(OpsError::Usage("unclassifiable SQL".into())),
    };
    let hoisted = if returns_rows && !read {
        hoisted_write_wrapper(node)?
    } else {
        None
    };
    Ok(GuestStmt {
        sql: strip_one_semi(trimmed),
        read,
        returns_rows,
        tag: if returns_rows { "" } else { tag },
        hoisted,
    })
}

/// Any INSERT / UPDATE / DELETE node in `v`'s serialized tree.
fn tree_has_write<T: serde::Serialize>(v: &T) -> Result<bool, OpsError> {
    let tree = serde_json::to_value(v).map_err(|_| OpsError::Usage("unclassifiable SQL".into()))?;
    let mut stack = vec![&tree];
    while let Some(v) = stack.pop() {
        match v {
            serde_json::Value::Object(m) => {
                if ["InsertStmt", "UpdateStmt", "DeleteStmt"].iter().any(|k| m.contains_key(*k)) {
                    return Ok(true);
                }
                stack.extend(m.values());
            }
            serde_json::Value::Array(a) => stack.extend(a.iter()),
            _ => {}
        }
    }
    Ok(false)
}

/// A parse tree as JSON without its source positions (`location`,
/// `stmt_location`, `stmt_len`), which differ between two texts of one tree.
fn tree_without_locations(tree: &pg_query::protobuf::ParseResult) -> Result<serde_json::Value, OpsError> {
    let mut v = serde_json::to_value(&tree.stmts).map_err(|_| OpsError::Usage("unclassifiable SQL".into()))?;
    let mut stack = vec![&mut v];
    while let Some(v) = stack.pop() {
        match v {
            serde_json::Value::Object(m) => {
                for k in ["location", "stmt_location", "stmt_len"] {
                    m.remove(k);
                }
                stack.extend(m.values_mut());
            }
            serde_json::Value::Array(a) => stack.extend(a.iter_mut()),
            _ => {}
        }
    }
    Ok(v)
}

/// The cap wrapper for a RETURNING write (or a SELECT on top of
/// data-modifying CTEs) whose own top-level WITH holds an INSERT, UPDATE
/// or DELETE. Postgres runs a data-modifying CTE only at the top level, so
/// [`returning_write_wrapper`] would nest it where Postgres refuses it.
/// Here the user's CTEs move up into the wrapper's WITH (same order, same
/// RECURSIVE) and the statement after them becomes `k2_guest_src`: the cap
/// still counts the rows the user's statement returns, and over the cap the
/// whole statement errors, so nothing is written. Rebuilt from the parse
/// tree (`pg_query` deparse), then parsed and checked again.
fn hoisted_write_wrapper(node: &pg_query::NodeEnum) -> Result<Option<String>, OpsError> {
    use pg_query::NodeEnum as N;
    let unclassifiable = || OpsError::Usage("unclassifiable SQL".into());
    let mut body = node.clone();
    let with = match &mut body {
        N::SelectStmt(s) => s.with_clause.take(),
        N::InsertStmt(s) => s.with_clause.take(),
        N::UpdateStmt(s) => s.with_clause.take(),
        N::DeleteStmt(s) => s.with_clause.take(),
        _ => None,
    };
    let Some(with) = with else { return Ok(None) };
    if !tree_has_write(&with.ctes)? {
        return Ok(None);
    }
    let mut outer = pg_query::parse(&returning_write_wrapper("SELECT 1"))
        .map_err(|_| unclassifiable())?
        .protobuf;
    let Some(N::SelectStmt(sel)) = outer.stmts.get_mut(0).and_then(|s| s.stmt.as_mut()).and_then(|n| n.node.as_mut()) else {
        return Err(unclassifiable());
    };
    let Some(wrapper_with) = sel.with_clause.as_mut() else {
        return Err(unclassifiable());
    };
    let Some(N::CommonTableExpr(src)) = wrapper_with.ctes.get_mut(0).and_then(|c| c.node.as_mut()) else {
        return Err(unclassifiable());
    };
    src.ctequery = Some(Box::new(pg_query::protobuf::Node { node: Some(body) }));
    let mut ctes = with.ctes;
    ctes.append(&mut wrapper_with.ctes);
    wrapper_with.ctes = ctes;
    wrapper_with.recursive = with.recursive;
    let sql = pg_query::deparse(&outer).map_err(|_| unclassifiable())?;
    let again = pg_query::parse(&sql).map_err(|_| unclassifiable())?;
    // The text Postgres gets must parse back to the tree that was built.
    if again.protobuf.stmts.len() != 1 || tree_without_locations(&again.protobuf)? != tree_without_locations(&outer)? {
        return Err(unclassifiable());
    }
    check_names(&collect_names(&again)?)?;
    Ok(Some(sql))
}

// ── the definer wrapper (the App-session lane) ──────────────────────────
//
// The lane logs in as the migrator and `SET ROLE`s to the App login (or
// `authenticated`). A function the App wrote could change the role back
// (`set_config('role', …)`, `RESET ROLE`, dynamic SQL), and the session
// user is the migrator. So the guest statement runs inside a SECURITY
// DEFINER function owned by exactly the role the lane sets: current_user,
// row security and grants are the same, and Postgres refuses any role
// change inside it ("cannot set parameter role within security-definer
// function"). Its search_path is the session's own, minus pg_temp, then
// pg_temp last (pg_catalog stays implicitly first, as in the session).

/// The lane's argv (its lock first) with the wrapper: right after the lock,
/// still as the migrator, `raw` is PREPAREd (only for its parameter types)
/// and the function is made: it runs `text_sql` (one text column out) or,
/// with a `tag`, a write without RETURNING whose command tag it returns as
/// one row. `values` (quoted literals) are bound to `$1…` with `USING`,
/// each cast to the type PREPARE found, so the statement's text never
/// holds a value. The lane's last step calls it.
///
/// The PREPARE and the DO run as the migrator, before SET ROLE and the
/// statement timeout. PREPARE only parses (its plan is never run: the
/// wrapper runs its own EXECUTE), and the DO reads the catalog with its own
/// search_path (pg_catalog, pg_temp), so neither runs App code. The DO's
/// dollar quote is new on every call and never appears in its body.
pub fn definer_wrap(args: &mut Vec<String>, raw: &str, text_sql: &str, tag: &str, role: &str, values: &[String]) {
    let lit = super::ops::pg_quote_literal;
    let vals = format!("ARRAY[{}]::pg_catalog.text[]", values.iter().map(|v| lit(v)).collect::<Vec<_>>().join(", "));
    // After the statement, still inside: deferred constraint triggers fire
    // here, not at COMMIT, and a WITH HOLD cursor (its query runs at
    // COMMIT) is refused. Both would otherwise run App code after the
    // wrapper returns, where a role change works.
    // Then a user-defined deferrable constraint trigger or a deferrable
    // exclusion constraint is refused: App code it runs can defer again (SET
    // CONSTRAINTS … DEFERRED) and queue work for COMMIT, and the pending
    // queue can't be read. The guest's message names nothing of the App's.
    // Nothing after this may run App code: the command-tag line's || is
    // pg_catalog's (an App's own ||(text, bigint) would otherwise win).
    let settle = format!(
        "SET CONSTRAINTS ALL IMMEDIATE; \
         IF EXISTS (SELECT 1 FROM pg_catalog.pg_cursors WHERE is_holdable) THEN RAISE EXCEPTION ''a cursor WITH HOLD is not allowed''; END IF; \
         d := ({}); \
         IF d IS NOT NULL THEN RAISE EXCEPTION ''this database has a deferrable constraint trigger or exclusion constraint; the App lane doesn''''t run with one in this release''; END IF;",
        super::ops::one_query::DEFERRABLE_TRIGGERS_SQL.replace('\'', "''")
    );
    let run = if tag.is_empty() {
        format!("'DECLARE d pg_catalog.text; BEGIN RETURN QUERY EXECUTE %L%s; {settle} END', q, u")
    } else {
        format!(
            "'DECLARE n bigint; d pg_catalog.text; BEGIN EXECUTE %L%s; GET DIAGNOSTICS n = ROW_COUNT; {settle} RETURN NEXT %L OPERATOR(pg_catalog.||) n::pg_catalog.text; END', q, u, {}",
            lit(&format!("{tag} "))
        )
    };
    let body = format!(
        "\nDECLARE q pg_catalog.text := {q}; u pg_catalog.text; sp pg_catalog.text; want pg_catalog.int4;\nBEGIN\n\
         SELECT pg_catalog.string_agg(pg_catalog.quote_ident(x.s::pg_catalog.text), ', ' ORDER BY x.o) INTO sp \
         FROM pg_catalog.unnest(pg_catalog.current_schemas(false)) WITH ORDINALITY AS x(s, o) \
         WHERE NOT pg_catalog.starts_with(x.s::pg_catalog.text, 'pg_temp');\n\
         PERFORM pg_catalog.set_config('search_path', 'pg_catalog, pg_temp', true);\n\
         SELECT coalesce((SELECT pg_catalog.cardinality(p.parameter_types) FROM pg_catalog.pg_prepared_statements p \
         WHERE p.name OPERATOR(pg_catalog.=) 'k2_guest_query'), 0) INTO want;\n\
         IF want OPERATOR(pg_catalog.<>) {given} THEN RAISE EXCEPTION 'wrong number of parameters: the statement takes %, % given', want, {given}; END IF;\n\
         SELECT coalesce(' USING ' OPERATOR(pg_catalog.||) pg_catalog.string_agg(pg_catalog.format('(%s)::%s', v.v, v.t), ', ' ORDER BY v.i), '') INTO u \
         FROM pg_catalog.pg_prepared_statements p, ROWS FROM (pg_catalog.unnest({vals}), pg_catalog.unnest(p.parameter_types::pg_catalog.text[])) WITH ORDINALITY AS v(v, t, i) \
         WHERE p.name OPERATOR(pg_catalog.=) 'k2_guest_query';\n\
         EXECUTE pg_catalog.format('CREATE FUNCTION pg_temp.k2_guest() RETURNS SETOF pg_catalog.text LANGUAGE plpgsql \
         SECURITY DEFINER SET search_path = %s AS %L', pg_catalog.concat_ws(', ', sp, 'pg_temp'), pg_catalog.format({run}));\n\
         EXECUTE pg_catalog.format('ALTER FUNCTION pg_temp.k2_guest() OWNER TO %I', {role});\n\
         END ",
        q = lit(text_sql),
        role = lit(role),
        given = values.len(),
    );
    let dq = loop {
        let dq = format!("$k2g{}$", uuid::Uuid::new_v4().simple());
        if !body.contains(&dq) {
            break dq;
        }
    };
    let at = args.iter().position(|a| a == "-c").map_or(args.len(), |i| i + 2);
    args.splice(at..at, ["-c".into(), format!("PREPARE k2_guest_query AS {raw}"), "-c".into(), format!("DO {dq}{body}{dq}")]);
    args.extend(["-c".into(), "SELECT * FROM pg_temp.k2_guest()".to_string()]);
}

/// Quote one JSON param for an EXECUTE argument list. The user SQL keeps `$1`.
pub fn quote_guest_param(v: &serde_json::Value) -> Result<String, OpsError> {
    match v {
        serde_json::Value::Null => Ok("NULL".into()),
        serde_json::Value::Bool(true) => Ok("'true'".into()),
        serde_json::Value::Bool(false) => Ok("'false'".into()),
        serde_json::Value::Number(n) => {
            let s = n.to_string();
            if s.is_empty()
                || !s.chars().all(|c| {
                    c.is_ascii_digit() || c == '.' || c == '-' || c == '+' || c == 'e' || c == 'E'
                })
            {
                return Err(OpsError::Usage(
                    "param number is not a SQL literal".into(),
                ));
            }
            Ok(s)
        }
        serde_json::Value::String(s) => Ok(super::ops::pg_quote_literal(s)),
        _ => Err(OpsError::Usage(
            "params must be string, number, boolean, or null".into(),
        )),
    }
}

pub fn quote_guest_params(params: &[serde_json::Value]) -> Result<String, OpsError> {
    let mut out = Vec::with_capacity(params.len());
    for p in params {
        out.push(quote_guest_param(p)?);
    }
    Ok(out.join(", "))
}

/// Fetch one past the cap. LIMIT is outside the user text.
pub fn rows_wrapper(user_sql: &str) -> String {
    format!(
        "SELECT to_json(k2_guest_src)::text FROM (\n{user_sql}\n) AS k2_guest_src LIMIT {}",
        GUEST_ROW_CAP + 1
    )
}

/// Text a RETURNING write raises inside its own statement when it would
/// return more than [`GUEST_ROW_CAP`] rows, so the write rolls back.
pub const ROW_CAP_MARKER: &str = "k2 row cap";

/// INSERT / UPDATE / DELETE … RETURNING. Postgres refuses a data-modifying
/// statement as a FROM subquery, so it is a top-level data-modifying CTE.
/// A LIMIT would not stop the write (the CTE always runs to completion),
/// so the cap is checked inside the statement: over the cap the whole
/// statement errors and nothing is applied.
pub fn returning_write_wrapper(user_sql: &str) -> String {
    format!(
        "WITH k2_guest_src AS (\n{user_sql}\n), \
         k2_guest_n AS (SELECT count(*) AS n FROM k2_guest_src) \
         SELECT to_json(k2_guest_src)::text FROM k2_guest_src, k2_guest_n \
         WHERE CASE WHEN k2_guest_n.n > {cap} \
         THEN ('{ROW_CAP_MARKER} ' || k2_guest_n.n)::int = 0 ELSE true END",
        cap = GUEST_ROW_CAP,
    )
}

/// The SQL actually sent for a classified guest statement (before
/// PREPARE): rows come back as one JSON text line each.
pub fn guest_exec_sql(stmt: &GuestStmt) -> String {
    match (stmt.returns_rows, stmt.read) {
        (false, _) => stmt.sql.clone(),
        (true, true) => rows_wrapper(&stmt.sql),
        (true, false) => match &stmt.hoisted {
            Some(sql) => sql.clone(),
            None => returning_write_wrapper(&stmt.sql),
        },
    }
}

pub fn guest_rows_json(stdout: &str) -> Result<serde_json::Value, OpsError> {
    let mut rows = Vec::new();
    for line in stdout.lines() {
        let t = line.trim();
        if t.is_empty() || !t.starts_with('{') {
            continue;
        }
        let v: serde_json::Value = serde_json::from_str(t)
            .map_err(|e| OpsError::Engine(format!("guest row is not json: {e}")))?;
        rows.push(v);
        if rows.len() > GUEST_ROW_CAP {
            return Err(OpsError::RowCap(
                "statement returned more than 5000 rows".into(),
            ));
        }
    }
    let columns: Vec<String> = rows
        .first()
        .and_then(|v| v.as_object())
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    let n = rows.len();
    Ok(serde_json::json!({
        "columns": columns,
        "rows": rows,
        "rowCount": n,
    }))
}

fn parse_command_tag(tag: &str) -> Result<u64, OpsError> {
    let mut parts = tag.split_whitespace();
    let kind = parts.next().unwrap_or("").to_ascii_uppercase();
    match kind.as_str() {
        "INSERT" => {
            let mut last = 0u64;
            let mut saw = false;
            for p in parts {
                if let Ok(n) = p.parse::<u64>() {
                    last = n;
                    saw = true;
                }
            }
            if saw {
                Ok(last)
            } else {
                Err(OpsError::Engine(format!("bad command tag: {tag}")))
            }
        }
        "UPDATE" | "DELETE" => {
            let n = parts.next().unwrap_or("");
            n.parse::<u64>()
                .map_err(|_| OpsError::Engine(format!("bad command tag: {tag}")))
        }
        _ => Err(OpsError::Engine(format!("bad command tag: {tag}"))),
    }
}

/// Last non-empty line is the user command tag. Earlier `-c` tags
/// (the lock INSERT, SET, PREPARE) are not the row count.
pub fn command_row_count(stdout: &str) -> Result<u64, OpsError> {
    let Some(tag) = stdout.lines().rev().map(str::trim).find(|l| !l.is_empty()) else {
        return Ok(0);
    };
    parse_command_tag(tag)
}

pub fn guest_command_json(stdout: &str) -> Result<serde_json::Value, OpsError> {
    let n = command_row_count(stdout)?;
    Ok(serde_json::json!({
        "rows": [],
        "rowCount": n,
    }))
}

/// A statement Postgres refused, as a guest may see it: the message
/// ([`guest_error_message`]), the SQLSTATE and severity, and the table,
/// column and constraint names Postgres attaches, each only when the
/// message already names it in double quotes. Never DETAIL or HINT (they
/// can hold row values, and the lane has never passed them), and never a
/// name read out of them: psql prints DETAIL and HINT verbatim, newlines
/// included, before its own name lines, so a value can hold a line that
/// looks like one.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PgRefusal {
    pub message: String,
    pub sqlstate: String,
    pub severity: String,
    pub table: Option<String>,
    pub column: Option<String>,
    pub constraint: Option<String>,
}

impl PgRefusal {
    /// The server or the link failed, not the statement: connection
    /// exceptions (08), insufficient resources (53), operator intervention
    /// that ends the session (57P01–57P05), system errors (58) and internal
    /// errors (XX). Those stay 502.
    pub fn is_server_failure(&self) -> bool {
        ["08", "53", "57P0", "58", "XX"].iter().any(|c| self.sqlstate.starts_with(c))
    }

    /// The fields added beside `code` and `hint` in the error body.
    pub fn fields(&self) -> serde_json::Map<String, serde_json::Value> {
        let mut m = serde_json::Map::new();
        m.insert("sqlstate".into(), self.sqlstate.clone().into());
        m.insert("severity".into(), self.severity.clone().into());
        for (k, v) in [("table", &self.table), ("column", &self.column), ("constraint", &self.constraint)] {
            if let Some(v) = v {
                m.insert(k.into(), v.clone().into());
            }
        }
        m
    }
}

/// A failed run is `<cmd> <argv…>: exit <code>: <stderr>`. The argv (lock
/// statement, SET ROLE, the wrapped user SQL) comes before the last marker
/// and is never read as the error.
fn psql_stderr(raw: &str) -> &str {
    match raw.rfind(": exit ") {
        Some(i) => &raw[i + ": exit ".len()..],
        None => raw,
    }
}

/// psql's report of one error (`-v VERBOSITY=verbose` adds the SQLSTATE
/// to the `ERROR:` line and the `TABLE NAME:` … `CONSTRAINT NAME:` lines
/// after it). The last line of each kind wins: psql's own come after
/// DETAIL, HINT and CONTEXT. Unfiltered: [`map_guest_engine`] keeps a name
/// only when the message quotes it.
fn parse_psql_error(stderr: &str) -> Option<PgRefusal> {
    let mut lines = stderr.lines();
    let first = lines.by_ref().find_map(|l| l.find("ERROR:").map(|i| l[i + "ERROR:".len()..].trim()))?;
    let (sqlstate, message) = match first.split_once(": ") {
        Some((code, rest)) if code.len() == 5 && code.bytes().all(|b| b.is_ascii_digit() || b.is_ascii_uppercase()) => {
            (code.to_string(), rest.trim().to_string())
        }
        _ => (String::new(), first.to_string()),
    };
    let mut out = PgRefusal { message, sqlstate, severity: "ERROR".into(), ..PgRefusal::default() };
    for l in lines {
        let l = l.trim_start();
        for (label, slot) in [("TABLE NAME:", &mut out.table), ("COLUMN NAME:", &mut out.column), ("CONSTRAINT NAME:", &mut out.constraint)] {
            if let Some(v) = l.strip_prefix(label).map(str::trim).filter(|v| !v.is_empty()) {
                *slot = Some(v.to_string());
            }
        }
    }
    Some(out)
}

/// The cap's own error: the marker and a count over [`GUEST_ROW_CAP`].
/// The same words with a smaller count (a guest casting the text itself)
/// are that guest's statement error.
fn is_row_cap_error(p: &PgRefusal) -> bool {
    let prefix = format!("invalid input syntax for type integer: \"{ROW_CAP_MARKER} ");
    let count = p.message.strip_prefix(&prefix).and_then(|r| r.strip_suffix('"'));
    (p.sqlstate.is_empty() || p.sqlstate == "22P02")
        && count.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) && n.parse::<u64>().ok().is_none_or(|n| n > GUEST_ROW_CAP as u64))
}

/// Map a failed guest psql run. The hint is [`guest_error_message`]; the
/// full text (argv, stderr) goes to the daemon log only. Only psql's own
/// report is read, never the argv: the wrapped user SQL there holds the
/// row-cap marker whatever went wrong.
pub fn map_guest_engine(err: String, internal: &[String]) -> OpsError {
    let stderr = psql_stderr(&err);
    let lower = stderr.to_ascii_lowercase();
    let parsed = parse_psql_error(stderr);
    let state = parsed.as_ref().map(|p| p.sqlstate.as_str()).unwrap_or("");
    if state == "57014" || lower.contains("canceling statement due to statement timeout") || lower.contains("sqlstate 57014") {
        return OpsError::StatementTimeout("statement exceeded 10s".into());
    }
    if parsed.as_ref().is_some_and(is_row_cap_error) {
        return OpsError::RowCap(format!("statement returned more than {GUEST_ROW_CAP} rows (nothing was written)"));
    }
    let hint = guest_error_logged(&err, internal);
    match parsed {
        Some(p) if !p.sqlstate.is_empty() && hint != GUEST_GENERIC_ERROR => {
            // A name the message already quotes adds nothing a guest
            // can't read in the hint, wherever its line came from.
            let quoted = |v: &String| !v.contains('\n') && hint.contains(&format!("\"{v}\""));
            let keep = |v: Option<String>| v.filter(|v| quoted(v) && !names_setup(v, internal, false));
            OpsError::Statement(Box::new(PgRefusal {
                table: keep(p.table),
                column: keep(p.column),
                constraint: keep(p.constraint),
                message: hint,
                ..p
            }))
        }
        _ => OpsError::Engine(hint),
    }
}

/// Hint shown to a guest when the message would name K2's own setup.
pub const GUEST_GENERIC_ERROR: &str = "database error (details are in the server log)";

/// Log the full failure for the owner, return what the guest may see.
pub fn guest_error_logged(raw: &str, internal: &[String]) -> String {
    eprintln!("[db/guest] statement failed: {raw}");
    guest_error_message(raw, internal)
}

/// `text` names K2's own setup (the lock tables, the prepared statement,
/// the migrator, a role) or one of this run's database and role names.
/// `quoted`: a message names objects in double quotes; a bare field value
/// is compared whole.
fn names_setup(text: &str, internal: &[String], quoted: bool) -> bool {
    let low = text.to_ascii_lowercase();
    const SETUP: [&str; 7] = [
        "k2_principal_lock",
        "k2_guest_query",
        "pg_temp",
        "_migrator",
        "set role",
        "role \"",
        "statement_timeout",
    ];
    if SETUP.iter().any(|t| low.contains(t)) {
        return true;
    }
    internal.iter().map(|n| n.trim().to_ascii_lowercase()).filter(|n| !n.is_empty()).any(|n| {
        let named = if quoted { low.contains(&format!("\"{n}\"")) } else { low == n };
        named || (n.starts_with("ws_") && low.contains(&n))
    })
}

/// What a guest (app session) sees when its psql run fails: only the
/// Postgres `ERROR:` message (without psql's SQLSTATE prefix), which the
/// app needs ("syntax error at or near …", "permission denied for table
/// jobs", "new row violates row-level security policy …"). Never the psql
/// command line, database or role names, or K2's own setup statements;
/// any message that names one of those becomes [`GUEST_GENERIC_ERROR`].
/// `internal` lists the database and role names for this run.
pub fn guest_error_message(raw: &str, internal: &[String]) -> String {
    let Some(msg) = parse_psql_error(psql_stderr(raw)).map(|p| p.message).filter(|m| !m.is_empty()) else {
        return GUEST_GENERIC_ERROR.into();
    };
    if names_setup(&msg, internal, true) {
        return GUEST_GENERIC_ERROR.into();
    }
    msg
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reject(sql: &str) {
        let err = classify_guest_sql(sql).expect_err(sql);
        assert_eq!(err.code(), "usage", "{sql} {}", err.hint());
    }

    #[test]
    fn functions_that_run_text_and_catalog_writes_are_refused() {
        // tablefunc's crosstab and connectby run SQL given as text.
        for sql in [
            "SELECT * FROM crosstab('SELECT 1, 2, 3') AS t(a int, b int)",
            "SELECT * FROM public.crosstab2('SELECT 1')",
            "SELECT * FROM extensions.connectby('t', 'id', 'parent', '1', 0) AS t(id text, p text, l int)",
            "SELECT query_to_xml('SELECT 1', true, true, '')",
        ] {
            reject(sql);
        }
        // pg_settings is set_config by another name; the catalog is the server's.
        for sql in [
            "UPDATE pg_settings SET setting = 'none' WHERE name = 'role'",
            "UPDATE pg_catalog.pg_settings SET setting = 'x' WHERE name = 'a'",
            "WITH x AS (UPDATE pg_settings SET setting = 'x' WHERE name = 'a' RETURNING 1) SELECT * FROM x",
            "DELETE FROM pg_catalog.pg_class",
        ] {
            reject(sql);
        }
        // The guest's own text can't defer constraints or open a cursor.
        for sql in ["SET CONSTRAINTS ALL DEFERRED", "SET CONSTRAINTS ALL IMMEDIATE", "DECLARE c CURSOR WITH HOLD FOR SELECT 1"] {
            reject(sql);
        }
        // Reading the catalog, and writing the App's own tables, stay fine.
        assert!(classify_guest_sql("SELECT name, setting FROM pg_settings").is_ok());
        assert!(classify_guest_sql("UPDATE public.notes SET body = 'x' WHERE id = 1").is_ok());
    }

    #[test]
    fn parser_rejects_second_statement_set_copy_create_grant_listen_set_config() {
        reject("SELECT 1; SELECT 2");
        reject("SET statement_timeout = '1s'");
        reject("COPY t TO STDOUT");
        reject("CREATE TABLE t (id int)");
        reject("GRANT SELECT ON t TO u");
        reject("LISTEN chan");
        reject("SELECT set_config('k2.skin_principal', 'x', true)");
        reject("SELECT k2.set_principal('00000000-0000-0000-0000-000000000001')");
        reject("DO $$ BEGIN NULL; END $$;");
        reject("BEGIN");
        reject("SELECT 1 INTO new_t");
        reject("CALL foo()");
        let err = classify_guest_sql("VACUUM").expect_err("vacuum");
        assert!(err.hint().contains("unclassifiable"), "{}", err.hint());
    }

    #[test]
    fn parser_refuses_every_way_a_guest_could_change_the_actor() {
        for sql in [
            // GUC / role changes.
            "SELECT set_config('k2.actor', 'agent:x', false)",
            "SELECT pg_catalog.set_config('role', 'postgres', true)",
            "WITH s AS (SELECT set_config('k2.actor', 'x', true)) SELECT * FROM s",
            "SET k2.actor = 'agent:x'",
            "SET ROLE postgres",
            "RESET ROLE",
            "RESET ALL",
            "SET SESSION AUTHORIZATION postgres",
            // The lock tables themselves.
            "INSERT INTO pg_temp.k2_actor_lock (kind, actor, principal) VALUES ('guest', 'guest:x', gen_random_uuid())",
            "UPDATE pg_temp.k2_actor_lock SET kind = 'guest'",
            "UPDATE k2_actor_lock SET actor = 'guest:x'",
            "DELETE FROM pg_temp.k2_actor_lock",
            "WITH d AS (DELETE FROM pg_temp.K2_ACTOR_LOCK RETURNING 1) SELECT * FROM d",
            "SELECT * FROM pg_temp.k2_actor_lock",
            "SELECT id FROM pg_temp.k2_principal_lock",
            "UPDATE pg_temp.k2_principal_lock SET id = gen_random_uuid()",
            "TRUNCATE pg_temp.k2_actor_lock",
            "DROP TABLE pg_temp.k2_actor_lock",
            "ALTER TABLE pg_temp.k2_actor_lock RENAME TO x",
            "CREATE TEMP TABLE k2_actor_lock (kind text)",
            // Transaction games around the lock.
            "BEGIN",
            "ROLLBACK",
            "DISCARD TEMP",
            "DISCARD ALL",
        ] {
            let err = classify_guest_sql(sql).expect_err(sql);
            assert_eq!(err.code(), "usage", "{sql} {}", err.hint());
        }
        // Reading the actor through the helpers is a plain read.
        let ok = classify_guest_sql("SELECT k2.actor_kind(), k2.actor(), k2.actor_info()")
            .expect("helpers are readable");
        assert!(ok.read && ok.returns_rows);
        let err = classify_guest_sql("SELECT * FROM pg_temp.k2_actor_lock").expect_err("lock");
        assert!(err.hint().contains("k2.actor_info()"), "{}", err.hint());
    }

    #[test]
    fn parser_refuses_k2_internal_tables_and_allows_volatile_function_calls() {
        for sql in [
            "SELECT * FROM _k2_store",
            "SELECT * FROM public._k2_migrations",
            "SELECT * FROM jobs WHERE id IN (SELECT id FROM _K2_STORE)",
            "WITH s AS (SELECT * FROM _k2_store) SELECT * FROM s",
            "UPDATE _k2_store SET doc = '{}'",
            "DELETE FROM _k2_migrations",
            "INSERT INTO _k2_store (collection, id, doc) VALUES ('a', 'b', '{}')",
        ] {
            let err = classify_guest_sql(sql).expect_err(sql);
            assert_eq!(err.code(), "usage", "{sql}");
            assert!(err.hint().contains("_k2_"), "{sql} {}", err.hint());
        }
        // An App's RLS walls call SECURITY INVOKER functions through the
        // query door; that stays a read statement that returns rows.
        let call = classify_guest_sql("select job_update($1,$2::jsonb)").expect("function call");
        assert!(call.read);
        assert!(call.returns_rows);
        assert_eq!(call.sql, "select job_update($1,$2::jsonb)");
        let ok = classify_guest_sql("SELECT * FROM k2_jobs").expect("not internal");
        assert!(ok.read);
    }

    #[test]
    fn guest_error_keeps_the_postgres_message_and_drops_the_command_line() {
        let internal = vec![
            "ws_abc".to_string(),
            "ws_abc_migrator".to_string(),
            "ws_abc_agent".to_string(),
            "app_user".to_string(),
        ];
        let argv = "/usr/bin/psql -h 127.0.0.1 -U ws_abc_migrator -d ws_abc -v ON_ERROR_STOP=1 -A \
            -c CREATE TEMP TABLE pg_temp.k2_principal_lock (id uuid) ON COMMIT PRESERVE ROWS; \
            -c SET ROLE \"app_user\" -c SET statement_timeout = '10s' -c selec 1";
        let user_errors = [
            ("ERROR:  syntax error at or near \"selec\"\nLINE 1: selec 1\n        ^", "syntax error at or near \"selec\""),
            ("ERROR:  permission denied for table jobs", "permission denied for table jobs"),
            (
                "ERROR:  new row violates row-level security policy for table \"jobs\"",
                "new row violates row-level security policy for table \"jobs\"",
            ),
            ("psql:<stdin>:1: ERROR:  relation \"nope\" does not exist", "relation \"nope\" does not exist"),
        ];
        for (stderr, want) in user_errors {
            let raw = format!("{argv}: exit Some(1): {stderr}");
            let got = guest_error_message(&raw, &internal);
            assert_eq!(got, want, "{raw}");
            for leak in ["ws_abc", "_migrator", "k2_principal_lock", "SET ROLE", "-U ", "/usr/bin/psql"] {
                assert!(!got.contains(leak), "{leak} leaked: {got}");
            }
        }
        // Messages about K2's own setup (role names, the lock, the db) are
        // replaced, not echoed.
        for stderr in [
            "ERROR:  permission denied to set role \"app_user\"",
            "ERROR:  role \"ws_abc_agent\" does not exist",
            "ERROR:  relation \"pg_temp.k2_principal_lock\" already exists",
            "FATAL:  password authentication failed for user \"ws_abc_migrator\"",
            "ERROR:  permission denied for database ws_abc",
            "",
        ] {
            let raw = format!("{argv}: exit Some(2): {stderr}");
            assert_eq!(guest_error_message(&raw, &internal), GUEST_GENERIC_ERROR, "{raw}");
        }
        // The user's own SQL text in argv never counts as the message.
        let raw = format!("{argv} -c SELECT 'ERROR: ws_abc_migrator': exit Some(1): ERROR:  division by zero");
        assert_eq!(guest_error_message(&raw, &internal), "division by zero");
        let mapped = map_guest_engine(format!("{argv}: exit Some(1): ERROR:  division by zero"), &internal);
        assert_eq!(mapped.code(), "engine");
        assert_eq!(mapped.hint(), "division by zero");
    }

    #[test]
    fn with_ending_select_is_read_and_insert_is_write() {
        let read = classify_guest_sql("WITH c AS (SELECT 1) SELECT * FROM c").expect("read");
        assert!(read.read);
        assert!(read.returns_rows);
        let write = classify_guest_sql("WITH c AS (SELECT 1 AS id) INSERT INTO t SELECT * FROM c")
            .expect("write");
        assert!(!write.read);
        assert!(!write.returns_rows);
        let ret = classify_guest_sql("INSERT INTO t (id) VALUES (1) RETURNING id").expect("ret");
        assert!(!ret.read);
        assert!(ret.returns_rows);
        let plain = classify_guest_sql("UPDATE t SET n = 1").expect("upd");
        assert!(!plain.returns_rows);
        assert!(!plain.sql.ends_with(';'));
    }

    #[test]
    fn returning_writes_use_a_top_level_cte_and_reads_keep_the_subquery() {
        for sql in [
            "INSERT INTO jobs (id) VALUES ($1) RETURNING id",
            "UPDATE jobs SET n = n + 1 WHERE id = $1 RETURNING *",
            "DELETE FROM jobs WHERE id = $1 RETURNING id",
            "WITH c AS (SELECT 1 AS id) INSERT INTO jobs SELECT * FROM c RETURNING id",
        ] {
            let stmt = classify_guest_sql(sql).expect(sql);
            assert!(!stmt.read && stmt.returns_rows, "{sql}");
            let out = guest_exec_sql(&stmt);
            assert!(out.starts_with("WITH k2_guest_src AS (\n"), "{out}");
            assert!(out.contains(&format!("\n{sql}\n)")), "user text kept as-is: {out}");
            assert!(!out.contains("FROM (\n"), "never a DML subquery: {out}");
            assert!(!out.contains("LIMIT"), "a LIMIT would not stop the write: {out}");
            assert!(out.contains("k2_guest_n.n > 5000"), "{out}");
            assert!(out.contains(ROW_CAP_MARKER), "{out}");
        }
        let read = classify_guest_sql("select job_update($1,$2::jsonb)").expect("call");
        let out = guest_exec_sql(&read);
        assert_eq!(out, rows_wrapper("select job_update($1,$2::jsonb)"));
        assert!(out.contains("LIMIT 5001"), "{out}");
        let plain = classify_guest_sql("UPDATE jobs SET n = 1").expect("plain");
        assert_eq!(guest_exec_sql(&plain), "UPDATE jobs SET n = 1", "plain writes are not wrapped");

        let cap = map_guest_engine(
            "psql …: exit Some(1): ERROR:  invalid input syntax for type integer: \"k2 row cap 5001\""
                .into(),
            &[],
        );
        assert_eq!(cap.code(), "row_cap");
        assert_eq!(cap.status(), "409 Conflict");
        assert!(cap.hint().contains("nothing was written"), "{}", cap.hint());
    }

    /// The names of the top-level WITH of `sql`, its RECURSIVE flag, and
    /// the node kind of each CTE's query.
    fn top_ctes(sql: &str) -> (Vec<(String, &'static str)>, bool) {
        let parsed = pg_query::parse(sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
        assert_eq!(parsed.protobuf.stmts.len(), 1, "{sql}");
        let Some(pg_query::NodeEnum::SelectStmt(sel)) = parsed.protobuf.stmts[0].stmt.as_ref().and_then(|n| n.node.clone()) else {
            panic!("not a SELECT: {sql}");
        };
        let with = sel.with_clause.clone().unwrap_or_else(|| panic!("no WITH: {sql}"));
        let kinds = with
            .ctes
            .iter()
            .map(|c| {
                let Some(pg_query::NodeEnum::CommonTableExpr(cte)) = c.node.as_ref() else { panic!("not a CTE: {sql}") };
                let kind = match cte.ctequery.as_ref().and_then(|q| q.node.as_ref()) {
                    Some(pg_query::NodeEnum::SelectStmt(s)) if s.with_clause.is_none() => "select",
                    Some(pg_query::NodeEnum::SelectStmt(_)) => "select with its own WITH",
                    Some(pg_query::NodeEnum::InsertStmt(s)) if s.with_clause.is_none() => "insert",
                    Some(pg_query::NodeEnum::UpdateStmt(s)) if s.with_clause.is_none() => "update",
                    Some(pg_query::NodeEnum::DeleteStmt(s)) if s.with_clause.is_none() => "delete",
                    other => panic!("unexpected CTE query {other:?}: {sql}"),
                };
                (cte.ctename.clone(), kind)
            })
            .collect();
        (kinds, with.recursive)
    }

    /// Field report 1a: Postgres runs a data-modifying CTE only at the top
    /// level, so nesting the user's WITH inside the cap wrapper made
    /// Postgres refuse the statement. The user's CTEs move up beside the
    /// wrapper's own; the cap still counts the rows the statement returns.
    #[test]
    fn data_modifying_ctes_move_up_beside_the_cap_wrapper() {
        let one = "WITH u AS (UPDATE title.obligations SET title_override = title_override \
                   WHERE id = '00000000-0000-4000-8000-000000000092' RETURNING 1) SELECT count(*) FROM u";
        for (sql, want, recursive) in [
            (one, vec![("u", "update"), ("k2_guest_src", "select"), ("k2_guest_n", "select")], false),
            (
                "WITH d AS (DELETE FROM queue WHERE id = $1 RETURNING *) INSERT INTO done SELECT * FROM d RETURNING id",
                vec![("d", "delete"), ("k2_guest_src", "insert"), ("k2_guest_n", "select")],
                false,
            ),
            (
                "WITH a AS (SELECT $1::int AS n), u AS (UPDATE jobs SET n = a.n FROM a RETURNING jobs.id) SELECT id FROM u ORDER BY id LIMIT 3",
                vec![("a", "select"), ("u", "update"), ("k2_guest_src", "select"), ("k2_guest_n", "select")],
                false,
            ),
            (
                "WITH RECURSIVE t(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM t WHERE n < 3), \
                 u AS (UPDATE jobs SET n = 0 WHERE n IN (SELECT n FROM t) RETURNING id) SELECT * FROM u",
                vec![("t", "select"), ("u", "update"), ("k2_guest_src", "select"), ("k2_guest_n", "select")],
                true,
            ),
            (
                "WITH u AS (UPDATE jobs SET n = 1 RETURNING id) SELECT id FROM u UNION ALL SELECT 0",
                vec![("u", "update"), ("k2_guest_src", "select"), ("k2_guest_n", "select")],
                false,
            ),
        ] {
            let stmt = classify_guest_sql(sql).unwrap_or_else(|e| panic!("{sql}: {}", e.hint()));
            assert!(!stmt.read && stmt.returns_rows, "{sql}");
            assert_eq!(stmt.sql, sql, "the classified text is the user's own");
            let out = guest_exec_sql(&stmt);
            assert_eq!(stmt.hoisted.as_deref(), Some(out.as_str()), "{sql}");
            let (ctes, rec) = top_ctes(&out);
            let names: Vec<(&str, &str)> = ctes.iter().map(|(n, k)| (n.as_str(), *k)).collect();
            assert_eq!(names, want, "{out}");
            assert_eq!(rec, recursive, "{out}");
            assert!(out.contains("k2_guest_n.n > 5000") && out.contains(ROW_CAP_MARKER), "{out}");
            assert!(!out.contains("LIMIT 5001"), "a LIMIT would not stop the write: {out}");
            if sql.contains("$1") {
                assert!(out.contains("$1"), "the placeholder stays a placeholder: {out}");
            }
        }
        // No data-modifying CTE in the user's WITH: the plain wrapper, as before.
        for sql in [
            "WITH c AS (SELECT 1 AS id) INSERT INTO jobs SELECT * FROM c RETURNING id",
            "UPDATE jobs SET n = 1 RETURNING id",
            "INSERT INTO jobs (id) VALUES ($1) RETURNING id",
        ] {
            let stmt = classify_guest_sql(sql).expect(sql);
            assert!(stmt.hoisted.is_none(), "{sql}");
            assert_eq!(guest_exec_sql(&stmt), returning_write_wrapper(sql));
        }
        // Reads and writes without RETURNING are never wrapped this way.
        for sql in ["WITH c AS (SELECT 1) SELECT * FROM c", "WITH d AS (DELETE FROM q RETURNING id) INSERT INTO done SELECT * FROM d"] {
            assert!(classify_guest_sql(sql).expect(sql).hoisted.is_none(), "{sql}");
        }
        // The guards run before the move, and on the moved statement again.
        for sql in [
            "WITH u AS (UPDATE jobs SET n = 1 RETURNING set_config('k2.actor', 'x', false)) SELECT * FROM u",
            "WITH u AS (DELETE FROM _k2_store RETURNING 1) SELECT count(*) FROM u",
            "WITH u AS (DELETE FROM pg_temp.k2_actor_lock RETURNING 1) SELECT count(*) FROM u",
        ] {
            let err = classify_guest_sql(sql).expect_err(sql);
            assert_eq!(err.code(), "usage", "{sql}");
        }
        let moved = classify_guest_sql(one).expect("1a").hoisted.expect("moved");
        let names = collect_names(&pg_query::parse(&moved).expect("parses")).expect("names");
        check_names(&names).expect("the moved statement passes the guards");
    }

    fn statement(e: OpsError) -> PgRefusal {
        match e {
            OpsError::Statement(p) => *p,
            other => panic!("not a refused statement: {} {} {}", other.status(), other.code(), other.hint()),
        }
    }

    /// psql's command line for a RETURNING write: it holds the wrapper, so
    /// the row-cap marker, whatever Postgres answers.
    fn returning_argv(sql: &str) -> String {
        let stmt = classify_guest_sql(sql).expect(sql);
        let argv = format!(
            "/usr/lib/postgresql/17/bin/psql -h 127.0.0.1 -U ws_abc_migrator -d ws_abc -v ON_ERROR_STOP=1 \
             -v VERBOSITY=verbose -X -A -c SET ROLE \"ws_abc_agent\" -c SET statement_timeout = '10s' -c {}",
            guest_exec_sql(&stmt)
        );
        assert!(argv.contains(ROW_CAP_MARKER), "{argv}");
        argv
    }

    /// Field reports 1c, 1d, 2a–2c: a statement Postgres refuses is that
    /// refusal (400, code engine, its SQLSTATE), never the row cap, even
    /// though the wrapped SQL in psql's argv holds the cap marker.
    #[test]
    fn a_refused_statement_is_its_refusal_with_its_sqlstate_never_the_row_cap() {
        let internal = vec!["ws_abc".to_string(), "ws_abc_migrator".to_string(), "ws_abc_agent".to_string()];
        let sandbox = "matters.sandbox: only a person with an admin grant may change it";
        let rls = "new row violates row-level security policy for table \"wall_grants\"";
        for (sql, stderr, state, hint) in [
            (
                "UPDATE title.matters SET sandbox = false WHERE job_id = '00000000-0000-4000-8000-000000000051' RETURNING job_id",
                format!("ERROR:  42501: {sandbox}\nCONTEXT:  PL/pgSQL function title.matters_guard() line 4 at RAISE\nLOCATION:  exec_stmt_raise, pl_exec.c:3911"),
                "42501",
                sandbox,
            ),
            (
                "INSERT INTO title.wall_grants (wall, person_id) VALUES ('admin', '00000000-0000-4000-8000-000000000042') RETURNING 1",
                format!("ERROR:  42501: {rls}\nLOCATION:  ExecWithCheckOptions, execMain.c:2201"),
                "42501",
                rls,
            ),
            (
                "WITH u AS (UPDATE title.matters SET sandbox = false RETURNING 1) SELECT count(*) FROM u",
                format!("ERROR:  42501: {sandbox}\nLOCATION:  exec_stmt_raise, pl_exec.c:3911"),
                "42501",
                sandbox,
            ),
            (
                "UPDATE title.matters SET no_such_column = 1 RETURNING job_id",
                "ERROR:  42703: column \"no_such_column\" of relation \"matters\" does not exist\nLINE 2: UPDATE title.matters SET no_such_column = 1 RETURNING job_id\n                                 ^\nLOCATION:  transformUpdateTargetList, analyze.c:2554".into(),
                "42703",
                "column \"no_such_column\" of relation \"matters\" does not exist",
            ),
        ] {
            let raw = format!("{}: exit Some(1): {stderr}", returning_argv(sql));
            let e = map_guest_engine(raw, &internal);
            assert_eq!((e.status(), e.code(), e.hint()), ("400 Bad Request", "engine", hint), "{sql}");
            let p = statement(e);
            assert_eq!((p.sqlstate.as_str(), p.severity.as_str()), (state, "ERROR"), "{sql}");
        }
        // Without RETURNING (2a–2c): the same answers.
        for (stderr, state) in [
            (format!("ERROR:  42501: {sandbox}"), "42501"),
            (format!("ERROR:  42501: {rls}"), "42501"),
            ("ERROR:  42703: column \"no_such_column\" does not exist\nLINE 2: SELECT no_such_column FROM title.matters\n               ^".to_string(), "42703"),
        ] {
            let p = statement(map_guest_engine(format!("psql -c x: exit Some(1): {stderr}"), &internal));
            assert_eq!(p.sqlstate, state, "{stderr}");
        }
        // The real cap still answers row_cap; the same words under another
        // SQLSTATE (a guest's own RAISE) do not.
        let cap = format!("{}: exit Some(1): ERROR:  22P02: invalid input syntax for type integer: \"{ROW_CAP_MARKER} 5001\"", returning_argv("UPDATE jobs SET n = 1 RETURNING id"));
        let cap = map_guest_engine(cap, &internal);
        assert_eq!((cap.status(), cap.code()), ("409 Conflict", "row_cap"), "{}", cap.hint());
        let raised = format!("psql: exit Some(1): ERROR:  P0001: invalid input syntax for type integer: \"{ROW_CAP_MARKER} 3\"");
        assert_eq!(statement(map_guest_engine(raised, &internal)).sqlstate, "P0001");
        // The marker with a count at or under the cap, or no count, is the
        // guest's own cast: a refused statement, not the cap.
        for count in ["7", "5000", "", "5001x", "x"] {
            let forged = format!("psql: exit Some(1): ERROR:  22P02: invalid input syntax for type integer: \"{ROW_CAP_MARKER} {count}\"");
            assert_eq!(statement(map_guest_engine(forged, &internal)).sqlstate, "22P02", "{count:?}");
        }
        let huge = format!("psql: exit Some(1): ERROR:  22P02: invalid input syntax for type integer: \"{ROW_CAP_MARKER} 99999999999999999999999\"");
        assert_eq!(map_guest_engine(huge, &internal).code(), "row_cap");
        // A timeout stays statement_timeout.
        let t = map_guest_engine("psql: exit Some(1): ERROR:  57014: canceling statement due to statement timeout".into(), &internal);
        assert_eq!(t.code(), "statement_timeout");
    }

    #[test]
    fn refusal_fields_are_postgres_names_never_detail_or_k2_setup() {
        let internal = vec!["ws_abc".to_string(), "ws_abc_migrator".to_string(), "ws_abc_agent".to_string()];
        let check = "ERROR:  23514: new row for relation \"wall_grants\" violates check constraint \"wall_grants_level_check\"\n\
                     DETAIL:  Failing row contains (home, t, secret-row-value).\n\
                     SCHEMA NAME:  title\nTABLE NAME:  wall_grants\nCONSTRAINT NAME:  wall_grants_level_check\n\
                     LOCATION:  ExecConstraints, execMain.c:2076";
        let e = map_guest_engine(format!("psql -c x: exit Some(1): {check}"), &internal);
        assert_eq!(e.status(), "400 Bad Request");
        let p = statement(e);
        assert_eq!(p.message, "new row for relation \"wall_grants\" violates check constraint \"wall_grants_level_check\"");
        assert_eq!((p.table.as_deref(), p.constraint.as_deref(), p.column.as_deref()), (Some("wall_grants"), Some("wall_grants_level_check"), None));
        let body = serde_json::Value::Object(p.fields()).to_string();
        assert!(!body.contains("secret-row-value") && !body.contains("detail") && !body.contains("schema"), "{body}");
        assert_eq!(
            serde_json::Value::Object(p.fields()),
            serde_json::json!({"sqlstate": "23514", "severity": "ERROR", "table": "wall_grants", "constraint": "wall_grants_level_check"})
        );
        // DETAIL, HINT and CONTEXT are printed verbatim, newlines included,
        // before psql's own name lines: a value holding a line that looks
        // like one never becomes a field (the Steward's L1, L4, L5).
        for (stderr, want) in [
            (
                "ERROR:  23514: new row for relation \"audit\" violates check constraint \"audit_note_check\"\n\
                 DETAIL:  Failing row contains (aaaaaaaaaaaa\nTABLE NAME:  , S3CRET-TOKEN-4471).\n\
                 SCHEMA NAME:  public\nTABLE NAME:  audit\nCONSTRAINT NAME:  audit_note_check",
                (Some("audit"), None, Some("audit_note_check")),
            ),
            (
                "ERROR:  23514: new row for relation \"audit\" violates check constraint \"audit_note_check\"\n\
                 DETAIL:  Failing row contains (aaaaaaaaaaaa\nCOLUMN NAME:  , S3CRET-TOKEN-4471).\n\
                 SCHEMA NAME:  public\nTABLE NAME:  audit\nCONSTRAINT NAME:  audit_note_check",
                (Some("audit"), None, Some("audit_note_check")),
            ),
            (
                "ERROR:  P0001: refused\nHINT:  for x\nCONSTRAINT NAME:  ask S3CRET-TOKEN-4471\n\
                 CONTEXT:  PL/pgSQL function raise_with_hint(text) line 5 at RAISE",
                (None, None, None),
            ),
            (
                "ERROR:  P0001: refused \"S3CRET-TOKEN-4471\"\nHINT:  x\nTABLE NAME:  S3CRET-TOKEN-4471",
                (Some("S3CRET-TOKEN-4471"), None, None),
            ),
        ] {
            let p = statement(map_guest_engine(format!("psql: exit Some(1): {stderr}"), &internal));
            assert_eq!((p.table.as_deref(), p.column.as_deref(), p.constraint.as_deref()), want, "{stderr}");
            let body = serde_json::Value::Object(p.fields()).to_string();
            if !p.message.contains("S3CRET") {
                assert!(!body.contains("S3CRET"), "{body}");
            }
        }
        let nn = "ERROR:  23502: null value in column \"reason\" of relation \"wall_grants\" violates not-null constraint\n\
                  DETAIL:  Failing row contains (x).\nSCHEMA NAME:  public\nTABLE NAME:  wall_grants\nCOLUMN NAME:  reason";
        let p = statement(map_guest_engine(format!("psql: exit Some(1): {nn}"), &internal));
        assert_eq!((p.table.as_deref(), p.column.as_deref()), (Some("wall_grants"), Some("reason")));
        // A field naming K2's setup or this run's database and roles is
        // dropped; the message is kept.
        let temp = "ERROR:  23505: duplicate key value violates unique constraint \"t_pkey\"\n\
                    SCHEMA NAME:  pg_temp_3\nTABLE NAME:  ws_abc\nCONSTRAINT NAME:  t_pkey";
        let p = statement(map_guest_engine(format!("psql: exit Some(1): {temp}"), &internal));
        assert_eq!((p.table, p.constraint.as_deref()), (None, Some("t_pkey")));
        // A message about K2's own setup: the generic hint, 502, no fields.
        for stderr in [
            "ERROR:  42501: permission denied to set role \"ws_abc_agent\"",
            "ERROR:  42P07: relation \"k2_principal_lock\" already exists",
            "FATAL:  28P01: password authentication failed for user \"ws_abc_migrator\"",
        ] {
            let e = map_guest_engine(format!("psql: exit Some(2): {stderr}"), &internal);
            assert_eq!((e.status(), e.code(), e.hint()), ("502 Bad Gateway", "engine", GUEST_GENERIC_ERROR), "{stderr}");
        }
        // Connection and server failures stay 502 (code engine), with their
        // SQLSTATE.
        for (stderr, state) in [
            ("ERROR:  08006: could not send data to client: Broken pipe", "08006"),
            ("ERROR:  57P01: terminating connection due to administrator command", "57P01"),
            ("ERROR:  57P03: the database system is starting up", "57P03"),
            ("ERROR:  53100: could not extend file: No space left on device", "53100"),
            ("ERROR:  53200: out of memory", "53200"),
            ("ERROR:  58P01: could not open file: No such file or directory", "58P01"),
            ("ERROR:  XX001: invalid page in block 0 of relation", "XX001"),
            ("ERROR:  XX000: unexpected internal state", "XX000"),
        ] {
            let e = map_guest_engine(format!("psql: exit Some(2): {stderr}"), &internal);
            assert_eq!((e.status(), e.code()), ("502 Bad Gateway", "engine"), "{stderr}");
            assert_eq!(statement(e).sqlstate, state);
        }
        // No SQLSTATE in the report (a psql without VERBOSITY): as before.
        let e = map_guest_engine("psql: exit Some(1): ERROR:  division by zero".into(), &internal);
        assert_eq!((e.status(), e.code(), e.hint()), ("502 Bad Gateway", "engine", "division by zero"));
        // The SQLSTATE prefix never reaches the hint.
        assert_eq!(guest_error_message("psql: exit Some(1): ERROR:  22012: division by zero", &internal), "division by zero");
    }

    /// Typical Postgres 16 guest SQL classifies the same under the 17
    /// grammar: (statement, read, returns_rows). Recorded by hand from the
    /// 16-grammar (pg_query 5.1.1) behaviour of the classifier: SELECT and
    /// WITH…SELECT are reads with rows, writes return rows only with
    /// RETURNING.
    const PG16_CORPUS: &[(&str, bool, bool)] = &[
        ("SELECT id, name FROM jobs WHERE id = $1", true, true),
        ("SELECT * FROM jobs ORDER BY created_at DESC LIMIT 10 OFFSET 20", true, true),
        ("WITH recent AS (SELECT * FROM jobs WHERE created_at > now() - interval '7 days') SELECT count(*) FROM recent", true, true),
        ("WITH RECURSIVE t(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM t WHERE n < 10) SELECT sum(n) FROM t", true, true),
        ("SELECT id, row_number() OVER (PARTITION BY owner ORDER BY created_at) AS rn FROM jobs", true, true),
        ("SELECT owner, avg(price) OVER w FROM jobs WINDOW w AS (PARTITION BY owner ORDER BY id ROWS BETWEEN 1 PRECEDING AND CURRENT ROW)", true, true),
        ("SELECT doc->>'title', doc #> '{a,b}', doc @> '{\"x\":1}'::jsonb FROM docs WHERE doc ? 'title'", true, true),
        ("SELECT jsonb_build_object('id', id, 'tags', tags), jsonb_set(doc, '{a}', '1') FROM jobs", true, true),
        ("SELECT jsonb_path_query(doc, '$.items[*] ? (@.price > 10)') FROM docs", true, true),
        ("SELECT doc IS JSON OBJECT, JSON_OBJECT('a': 1), JSON_ARRAY(1, 2), JSON_ARRAYAGG(id) FROM docs", true, true),
        ("SELECT json_agg(t) FROM (SELECT id FROM jobs) t", true, true),
        ("INSERT INTO jobs (id, name) VALUES ($1, $2) ON CONFLICT (id) DO UPDATE SET name = EXCLUDED.name", false, false),
        ("INSERT INTO jobs (id) VALUES ($1) ON CONFLICT DO NOTHING RETURNING id", false, true),
        ("INSERT INTO jobs SELECT * FROM staging", false, false),
        ("UPDATE jobs SET n = n + 1 WHERE id = $1 RETURNING n", false, true),
        ("UPDATE jobs SET (a, b) = (SELECT 1, 2) WHERE id = $1", false, false),
        ("UPDATE jobs j SET owner = o.id FROM owners o WHERE o.name = j.owner_name", false, false),
        ("DELETE FROM jobs USING owners o WHERE jobs.owner = o.id AND o.gone", false, false),
        ("WITH moved AS (DELETE FROM queue WHERE id = $1 RETURNING *) INSERT INTO done SELECT * FROM moved", false, false),
        ("SELECT j.id, l.* FROM jobs j CROSS JOIN LATERAL (SELECT * FROM logs WHERE logs.job = j.id ORDER BY at DESC LIMIT 1) l", true, true),
        ("SELECT count(*) FILTER (WHERE done) AS done, count(*) FROM jobs", true, true),
        ("SELECT DISTINCT ON (owner) owner, id FROM jobs ORDER BY owner, created_at DESC", true, true),
        ("SELECT ARRAY[1,2,3] && tags, tags[1], array_agg(id ORDER BY id) FROM jobs GROUP BY tags", true, true),
        ("SELECT unnest($1::int[])", true, true),
        ("SELECT id::text, CAST(price AS numeric(10,2)), '2024-01-01'::date FROM jobs", true, true),
        ("SELECT CASE WHEN n > 1 THEN 'many' ELSE 'one' END, COALESCE(name, ''), NULLIF(a, b) FROM jobs", true, true),
        ("SELECT * FROM jobs WHERE name ILIKE '%x%' AND id = ANY($1::uuid[])", true, true),
        ("SELECT * FROM jobs WHERE EXISTS (SELECT 1 FROM logs WHERE logs.job = jobs.id)", true, true),
        ("SELECT owner, count(*) FROM jobs GROUP BY ROLLUP (owner) HAVING count(*) > 1", true, true),
        ("SELECT * FROM jobs a JOIN owners b ON a.owner = b.id LEFT JOIN logs c USING (id)", true, true),
        ("SELECT 1 UNION SELECT 2 INTERSECT SELECT 2 EXCEPT SELECT 3", true, true),
        ("SELECT * FROM generate_series(1, 10) AS g(n)", true, true),
        ("SELECT * FROM jobs FOR UPDATE SKIP LOCKED", true, true),
        ("SELECT to_tsvector('english', body) @@ plainto_tsquery($1) FROM docs", true, true),
        ("SELECT now() AT TIME ZONE 'UTC', extract(epoch FROM now())", true, true),
        ("SELECT * FROM jobs TABLESAMPLE SYSTEM (10)", true, true),
        ("SELECT k2.skin_uid(), k2.actor_info()", true, true),
        ("select job_update($1,$2::jsonb)", true, true),
    ];

    #[test]
    fn postgres_16_guest_sql_classifies_the_same_under_the_17_grammar() {
        for (sql, read, rows) in PG16_CORPUS {
            let stmt = classify_guest_sql(sql).unwrap_or_else(|e| panic!("{sql}: {}", e.hint()));
            assert_eq!((stmt.read, stmt.returns_rows), (*read, *rows), "{sql}");
            assert_eq!(stmt.sql, *sql, "user text kept as-is");
        }
        // The statements the other tests in this module accept, again.
        for (sql, read, rows) in [
            ("WITH c AS (SELECT 1) SELECT * FROM c", true, true),
            ("WITH c AS (SELECT 1 AS id) INSERT INTO t SELECT * FROM c", false, false),
            ("INSERT INTO t (id) VALUES (1) RETURNING id", false, true),
            ("UPDATE t SET n = 1", false, false),
            ("DELETE FROM jobs WHERE id = $1 RETURNING id", false, true),
            ("SELECT k2.actor_kind(), k2.actor(), k2.actor_info()", true, true),
            ("SELECT * FROM k2_jobs", true, true),
            ("SELECT $1::text", true, true),
        ] {
            let stmt = classify_guest_sql(sql).unwrap_or_else(|e| panic!("{sql}: {}", e.hint()));
            assert_eq!((stmt.read, stmt.returns_rows), (read, rows), "{sql}");
        }
    }

    /// Words 17 made keywords (SQL/JSON, MERGE … RETURNING) still work as
    /// bare column and table names where Postgres 17 allows them, so 16
    /// guest SQL that used them keeps parsing.
    #[test]
    fn words_that_became_keywords_in_17_still_work_as_names() {
        for sql in [
            "SELECT json_table FROM t",
            "SELECT merge_action FROM t",
            "SELECT format, path, nested, plan FROM t",
            "SELECT t.json_table, t.merge_action, t.path FROM t",
            "SELECT empty, keep, omit, quotes, string, conditional, unconditional, scalar FROM t",
            "SELECT id FROM path",
            "SELECT id FROM nested",
            "INSERT INTO t (path, nested, format) VALUES ($1, $2, $3)",
            "UPDATE t SET path = $1, nested = $2 WHERE format = $3",
            "SELECT 1 AS path, 2 AS nested, 3 AS format",
        ] {
            let stmt = classify_guest_sql(sql).unwrap_or_else(|e| panic!("{sql}: {}", e.hint()));
            assert_eq!(stmt.sql, sql);
        }
    }

    fn refused_for(sql: &str, needle: &str) {
        let err = classify_guest_sql(sql).expect_err(sql);
        assert_eq!(err.code(), "usage", "{sql}");
        assert!(err.hint().contains(needle), "{sql}: {}", err.hint());
    }

    /// V15: the guest guards hold on 17 syntax. Calls and tables hidden in
    /// the SQL/JSON nodes, arrays, named arguments, FILTER and window
    /// clauses are refused, at any depth of CTE and subquery.
    #[test]
    fn guest_guards_hold_inside_17_sql_json_and_other_unwalked_nodes() {
        const SC: &str = "set_config('k2.actor', 'agent:x', false)";
        for call in [SC, "k2.set_principal(NULL)", "k2.clear_principal()", "pg_catalog.set_config('role', 'postgres', true)"] {
            for sql in [
                format!("SELECT * FROM JSON_TABLE({call}::jsonb, '$' COLUMNS (a int PATH '$.a')) jt"),
                format!("SELECT * FROM JSON_TABLE('{{}}'::jsonb, '$' PASSING {call} AS v COLUMNS (a text PATH '$')) jt"),
                format!("SELECT * FROM JSON_TABLE('[]'::jsonb, '$[*]' COLUMNS (a text PATH '$' DEFAULT {call} ON EMPTY)) jt"),
                format!("SELECT * FROM JSON_TABLE('[]'::jsonb, '$[*]' COLUMNS (NESTED PATH '$.x' COLUMNS (b text PATH '$' DEFAULT {call} ON ERROR))) jt"),
                format!("SELECT JSON_VALUE({call}::jsonb, '$')"),
                format!("SELECT JSON_VALUE('{{}}'::jsonb, '$.a' RETURNING text DEFAULT {call} ON EMPTY)"),
                format!("SELECT JSON_QUERY('{{}}'::jsonb, '$' PASSING {call} AS x)"),
                format!("SELECT JSON_EXISTS(jsonb_build_object('a', {call}), '$.a')"),
                format!("SELECT JSON_SERIALIZE(JSON({call}))"),
                format!("SELECT JSON_SCALAR({call})"),
                format!("SELECT JSON_OBJECT('k': {call})"),
                format!("SELECT JSON_ARRAY({call}, 1)"),
                format!("SELECT JSON_ARRAY(SELECT {call})"),
                format!("SELECT JSON_ARRAYAGG({call}) FROM jobs"),
                format!("SELECT JSON_OBJECTAGG('k': {call}) FROM jobs"),
                format!("SELECT ARRAY[{call}]"),
                format!("SELECT (ARRAY[{call}])[1]"),
                format!("SELECT count(*) FILTER (WHERE {call} IS NOT NULL) FROM jobs"),
                format!("SELECT row_number() OVER (ORDER BY {call}) FROM jobs"),
                format!("SELECT job_update(x => {call})"),
                format!("SELECT * FROM ROWS FROM (generate_series(1, 2), jsonb_each({call}::jsonb)) r"),
                format!("UPDATE jobs SET doc = JSON_OBJECT('a': {call}) RETURNING id"),
                format!("INSERT INTO jobs (doc) VALUES (JSON_ARRAY({call}))"),
                format!("DELETE FROM jobs WHERE JSON_EXISTS(doc, '$ ? (@ == $v)' PASSING {call} AS v)"),
                format!("WITH a AS (WITH b AS (SELECT JSON_VALUE({call}::jsonb, '$') AS v) SELECT * FROM b) SELECT * FROM a"),
                format!("SELECT * FROM jobs WHERE id IN (SELECT id FROM (SELECT ARRAY[{call}] AS id) s)"),
            ] {
                refused_for(&sql, "set_config");
            }
        }
        for table in ["_k2_store", "public._k2_migrations", "pg_temp.k2_principal_lock", "pg_temp.k2_actor_lock"] {
            let needle = if table.contains("_k2_") { "_k2_" } else { "session locks" };
            for sql in [
                format!("SELECT * FROM JSON_TABLE((SELECT to_jsonb(x) FROM {table} x LIMIT 1), '$' COLUMNS (a text PATH '$.a')) jt"),
                format!("SELECT JSON_VALUE((SELECT to_jsonb(x) FROM {table} x LIMIT 1), '$.a')"),
                format!("SELECT JSON_OBJECT('a': (SELECT count(*) FROM {table}))"),
                format!("SELECT JSON_ARRAY((SELECT count(*) FROM {table}))"),
                format!("SELECT ARRAY[(SELECT count(*) FROM {table})]"),
                format!("SELECT count(*) FILTER (WHERE EXISTS (SELECT 1 FROM {table})) FROM jobs"),
                format!("WITH a AS (WITH b AS (SELECT JSON_QUERY((SELECT to_jsonb(x) FROM {table} x), '$') AS v) SELECT * FROM b) SELECT * FROM a"),
            ] {
                refused_for(&sql, needle);
            }
        }
        // MERGE (17 adds RETURNING and merge_action()) stays unclassifiable.
        for sql in [
            "MERGE INTO jobs j USING (SELECT 1 AS id) s ON j.id = s.id WHEN MATCHED THEN UPDATE SET n = 1 RETURNING merge_action(), j.*",
            "MERGE INTO jobs j USING (SELECT 1 AS id) s ON j.id = s.id WHEN NOT MATCHED THEN INSERT (id) VALUES (s.id)",
            "WITH m AS (MERGE INTO jobs j USING src s ON j.id = s.id WHEN MATCHED THEN DELETE RETURNING j.id) SELECT * FROM m",
        ] {
            let err = classify_guest_sql(sql).expect_err(sql);
            assert_eq!(err.code(), "usage", "{sql}");
            assert!(err.hint().contains("unclassifiable"), "{sql}: {}", err.hint());
        }
        // A SELECT on top of a data-modifying CTE writes: it needs the
        // write cap (`read == false`), not the read one.
        for sql in [
            "WITH d AS (DELETE FROM jobs WHERE id = $1 RETURNING id) SELECT * FROM d",
            "WITH u AS (UPDATE jobs SET n = 1 RETURNING id) SELECT count(*) FROM u",
            "WITH i AS (INSERT INTO jobs (id) VALUES (1) RETURNING id) SELECT JSON_ARRAYAGG(id) FROM i",
        ] {
            let stmt = classify_guest_sql(sql).unwrap_or_else(|e| panic!("{sql}: {}", e.hint()));
            assert!(!stmt.read && stmt.returns_rows, "{sql}");
        }
        let merge = classify_guest_sql(
            "MERGE INTO jobs j USING (SELECT 1 AS id) s ON j.id = s.id WHEN MATCHED THEN UPDATE SET n = 1 RETURNING merge_action(), j.*",
        )
        .expect_err("merge");
        assert!(merge.hint().contains("unclassifiable"), "{}", merge.hint());
        // The plain SQL/JSON reads themselves are fine.
        for sql in [
            "SELECT * FROM JSON_TABLE(doc, '$.items[*]' COLUMNS (id int PATH '$.id', name text PATH '$.name')) jt",
            "SELECT JSON_VALUE(doc, '$.a' RETURNING int), JSON_QUERY(doc, '$.b'), JSON_EXISTS(doc, '$.c') FROM docs",
            "SELECT JSON_SERIALIZE(JSON('{\"a\":1}')), JSON_SCALAR(1)",
        ] {
            let ok = classify_guest_sql(sql).unwrap_or_else(|e| panic!("{sql}: {}", e.hint()));
            assert!(ok.read && ok.returns_rows, "{sql}");
        }
    }

    /// Verified, not assumed: pg_query's own walker misses calls in these
    /// nodes, which is why the classifier walks the whole tree.
    #[test]
    fn pg_query_walker_misses_calls_the_full_walk_finds() {
        for sql in [
            "SELECT JSON_VALUE(set_config('a', 'b', false)::jsonb, '$')",
            "SELECT ARRAY[set_config('a', 'b', false)]",
        ] {
            let parsed = pg_query::parse(sql).unwrap();
            let lib = parsed.functions();
            let ours = collect_names(&parsed).unwrap().functions;
            assert!(ours.iter().any(|f| f == "set_config"), "{sql}: {ours:?}");
            assert!(!lib.iter().any(|f| f == "set_config"), "{sql}: pg_query now walks this node ({lib:?}); keep the full walk anyway");
        }
    }

    /// 18-only syntax doesn't parse under the 17 grammar, so the guest
    /// door refuses it (fail closed) until a pg_query with the 18 grammar
    /// exists. A bare `old.x` in RETURNING is a plain column reference to
    /// 17 (the server answers it); 18's `RETURNING WITH (OLD AS …)` is not.
    #[test]
    fn postgres_18_only_syntax_is_refused() {
        for sql in [
            "UPDATE jobs SET n = 1 RETURNING WITH (OLD AS o, NEW AS n) o.n, n.n",
            "DELETE FROM jobs RETURNING WITH (OLD AS o) o.*",
            "INSERT INTO jobs (id) VALUES (1) RETURNING WITH (NEW AS n) n.id",
            "CREATE TABLE r (id int, during tstzrange, PRIMARY KEY (id, during WITHOUT OVERLAPS))",
            "CREATE TABLE v (a int, b int GENERATED ALWAYS AS (a * 2) VIRTUAL)",
        ] {
            assert!(pg_query::parse(sql).is_err(), "17 grammar parses an 18-only form: {sql}");
            let err = classify_guest_sql(sql).expect_err(sql);
            assert_eq!(err.code(), "usage", "{sql}");
            assert!(err.hint().contains("unclassifiable"), "{sql}: {}", err.hint());
        }
    }

    #[test]
    fn quote_keeps_user_placeholders_out_of_the_literal() {
        assert_eq!(
            quote_guest_param(&serde_json::json!("O'Brien")).unwrap(),
            "'O''Brien'"
        );
        assert_eq!(quote_guest_param(&serde_json::json!(1.5)).unwrap(), "1.5");
        assert_eq!(quote_guest_param(&serde_json::json!(true)).unwrap(), "'true'");
        assert_eq!(quote_guest_param(&serde_json::json!(null)).unwrap(), "NULL");
        assert!(quote_guest_param(&serde_json::json!({"a": 1})).is_err());
        let stmt = classify_guest_sql("SELECT $1::text").unwrap();
        assert!(stmt.sql.contains("$1"));
        let wrapped = rows_wrapper(&stmt.sql);
        assert!(wrapped.contains("SELECT $1::text"));
        assert!(!wrapped.contains("SELECT $1::text LIMIT"));
        assert!(wrapped.contains("LIMIT 5001"));
    }

    #[test]
    fn row_cap_and_command_tag_and_timeout() {
        let mut lines = String::new();
        for _ in 0..GUEST_ROW_CAP {
            lines.push_str("{\"a\":1}\n");
        }
        let ok = guest_rows_json(&lines).expect("5000");
        assert_eq!(ok["rowCount"], GUEST_ROW_CAP);
        assert_eq!(ok["columns"][0], "a");
        lines.push_str("INSERT 0 1\n");
        lines.push_str("{\"a\":1}\n");
        let err = guest_rows_json(&lines).expect_err("5001");
        assert_eq!(err.code(), "row_cap");
        assert_eq!(err.status(), "409 Conflict");
        assert_eq!(err.hint(), "statement returned more than 5000 rows");

        let tag = "CREATE TABLE\nINSERT 0 1\nSET\nINSERT 0 4\n";
        assert_eq!(command_row_count(tag).unwrap(), 4);
        assert_eq!(command_row_count("").unwrap(), 0);
        assert_eq!(command_row_count("UPDATE 3").unwrap(), 3);
        assert_eq!(command_row_count("DELETE 0").unwrap(), 0);
        let body = guest_command_json("INSERT 0 2").unwrap();
        assert_eq!(body["rows"].as_array().unwrap().len(), 0);
        assert_eq!(body["rowCount"], 2);

        let timeout = map_guest_engine(
            "psql: ERROR:  canceling statement due to statement timeout".into(),
            &[],
        );
        assert_eq!(timeout.code(), "statement_timeout");
        assert_eq!(timeout.hint(), "statement exceeded 10s");
        let state = map_guest_engine("ERROR: SQLSTATE 57014".into(), &[]);
        assert_eq!(state.code(), "statement_timeout");
    }
}
